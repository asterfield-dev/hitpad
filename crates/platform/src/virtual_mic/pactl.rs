//! Разбор вывода `pactl` и решение, что загружать и снимать. Без побочных эффектов.

use serde_json::Value;

pub const SINK: &str = "kvak_feed";
pub const SOURCE: &str = "kvak_microphone";

/// Загруженный модуль PulseAudio.
#[derive(Debug, PartialEq, Eq)]
pub struct Module {
    pub id: u32,
    pub name: String,
    pub args: String,
}

/// `pactl list short modules`: "номер \t имя \t аргументы \t".
pub fn parse_modules(output: &str) -> Vec<Module> {
    output
        .lines()
        .filter_map(|line| {
            let mut fields = line.split('\t');
            let id = fields.next()?.trim().parse().ok()?;
            let name = fields.next()?.to_owned();
            let args = fields.next().unwrap_or_default().to_owned();
            Some(Module { id, name, args })
        })
        .collect()
}

fn has_arg(module: &Module, arg: &str) -> bool {
    module.args.split_ascii_whitespace().any(|token| token == arg)
}

fn is_our_sink(module: &Module) -> bool {
    module.name == "module-null-sink" && has_arg(module, &format!("sink_name={SINK}"))
}

fn is_our_source(module: &Module) -> bool {
    module.name == "module-remap-source" && has_arg(module, &format!("source_name={SOURCE}"))
}

/// Все наши модули в порядке снятия: сначала источник, потом sink, на котором он стоит.
pub fn ours(modules: &[Module]) -> Vec<u32> {
    let sources = modules.iter().filter(|m| is_our_source(m));
    sources.chain(modules.iter().filter(|m| is_our_sink(m))).map(|m| m.id).collect()
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub unload: Vec<u32>,
    pub load_sink: bool,
    pub load_source: bool,
}

/// Оставляет по одному годному модулю, лишние снимает.
pub fn plan(modules: &[Module]) -> Plan {
    let sink = modules.iter().find(|m| is_our_sink(m)).map(|m| m.id);
    // Источник без sink или на чужом мониторе бесполезен.
    let source = sink.and_then(|_| {
        let master = format!("master={SINK}.monitor");
        modules.iter().find(|m| is_our_source(m) && has_arg(m, &master)).map(|m| m.id)
    });
    Plan {
        unload: ours(modules).into_iter().filter(|id| Some(*id) != sink && Some(*id) != source).collect(),
        load_sink: sink.is_none(),
        load_source: source.is_none(),
    }
}

pub fn sink_args() -> [String; 3] {
    ["module-null-sink".into(), format!("sink_name={SINK}"), properties_arg("sink_properties", "Kvak Feed")]
}

pub fn source_args() -> [String; 4] {
    [
        "module-remap-source".into(),
        format!("source_name={SOURCE}"),
        format!("master={SINK}.monitor"),
        properties_arg("source_properties", "Kvak Microphone"),
    ]
}

/// Пробел требует двух слоёв кавычек: внешние снимает разбор аргументов модуля
/// (pa_modargs, module_args_add_props), внутренние разбор списка свойств.
fn properties_arg(key: &str, description: &str) -> String {
    format!("{key}=\"device.description='{description}'\"")
}

/// Строка "Default Sink: имя" из `pactl info` (с LC_ALL=C).
pub fn info_field<'a>(info: &'a str, key: &str) -> Option<&'a str> {
    let value = info.lines().find_map(|line| line.strip_prefix(key)?.strip_prefix(':'))?.trim();
    (!value.is_empty()).then_some(value)
}

pub fn is_ours_device(name: &str) -> bool {
    // Монитор нашего sink тоже нельзя делать микрофоном по умолчанию.
    name == SINK || name == SOURCE || name == format!("{SINK}.monitor")
}

/// Что вернуть по умолчанию, если после загрузки им стало наше устройство.
/// `list`: вывод `pactl list short sinks` или `sources`.
pub fn restore_default(current: Option<&str>, previous: Option<&str>, list: &str) -> Option<String> {
    if !current.is_some_and(is_ours_device) {
        return None;
    }
    if let Some(previous) = previous.filter(|name| !is_ours_device(name)) {
        return Some(previous.into());
    }
    // Прежним тоже было наше (остаток после падения): берём первое настоящее.
    list.lines()
        .filter_map(|line| line.split('\t').nth(1))
        .find(|name| !is_ours_device(name) && !name.ends_with(".monitor"))
        .map(str::to_owned)
}

/// Номер устройства из `pactl list short sources`.
pub fn index_of(list: &str, name: &str) -> Option<u32> {
    let line = list.lines().find(|line| line.split('\t').nth(1) == Some(name))?;
    line.split('\t').next()?.trim().parse().ok()
}

fn source_outputs(json: &str) -> Vec<Value> {
    serde_json::from_str(json).unwrap_or_default()
}

pub fn any(json: &str) -> bool {
    !source_outputs(json).is_empty()
}

/// Кто пишет с устройства `source`, кроме процесса `me`: по `pactl -f json list source-outputs`.
pub fn readers(json: &str, source: u32, me: u32) -> Vec<Option<String>> {
    let text = |output: &Value, key: &str| {
        Some(output["properties"][key].as_str()?.to_owned()).filter(|text| !text.is_empty())
    };
    source_outputs(json)
        .iter()
        .filter(|output| output["source"] == source && output["corked"] != true)
        // Индикаторы уровня в настройках звука: они открыты на каждом устройстве.
        .filter(|output| {
            output["resample_method"] != "peaks"
                && text(output, "media.name").as_deref() != Some("Peak detect")
        })
        .filter(|output| text(output, "application.process.id") != Some(me.to_string()))
        .map(|output| {
            let binary = text(output, "application.process.binary");
            // Discord и Zoom называют себя «WEBRTC VoiceEngine» и «ZOOM VoiceEngine».
            match text(output, "application.name") {
                Some(name) if !name.ends_with("VoiceEngine") || binary.is_none() => {
                    Some(name.strip_suffix(" input").unwrap_or(&name).to_owned())
                }
                _ => binary,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = "1\tmodule-device-restore\t\t\n\
        20\tmodule-null-sink\tsink_name=other sink_properties=device.description=X\t\n\
        21\tmodule-null-sink\tsink_name=kvak_feed sink_properties=\"device.description='Kvak Feed'\"\t\n\
        22\tmodule-remap-source\tsource_name=kvak_microphone master=kvak_feed.monitor\t\n\
        536870913\tmodule-null-sink\tsink_name=kvak_feed\n\
        23\tmodule-remap-source\tsource_name=kvak_microphone master=alsa_input.usb\t\n\
        24\tmodule-remap-source\tsource_name=kvak_microphone2 master=kvak_feed.monitor\t\n\
        мусор без номера\n";

    #[test]
    fn parses_and_keeps_one_of_each() {
        let modules = parse_modules(LIST);
        assert_eq!(modules.len(), 7);
        assert_eq!(ours(&modules), [22, 23, 21, 536870913]);
        assert_eq!(plan(&modules), Plan { unload: vec![23, 536870913], ..Plan::default() });
    }

    #[test]
    fn empty_system_loads_both() {
        assert_eq!(plan(&[]), Plan { unload: vec![], load_sink: true, load_source: true });
    }

    #[test]
    fn orphan_source_is_reloaded() {
        let modules =
            parse_modules("5\tmodule-remap-source\tsource_name=kvak_microphone master=kvak_feed.monitor\n");
        assert_eq!(plan(&modules), Plan { unload: vec![5], load_sink: true, load_source: true });
    }

    #[test]
    fn info_and_defaults() {
        let info = "Server Name: x\nDefault Sink: kvak_feed\nDefault Source: alsa_input.a\n";
        assert_eq!(info_field(info, "Default Sink"), Some("kvak_feed"));
        assert_eq!(info_field(info, "Default Source"), Some("alsa_input.a"));
        assert_eq!(info_field("", "Default Sink"), None);

        let sinks = "1\tkvak_feed\tmodule\n2\talsa_output.a\tmodule\n";
        let restored = |current, previous| restore_default(Some(current), previous, sinks);
        assert_eq!(restored("alsa_output.b", Some("alsa_output.a")), None);
        assert_eq!(restored("kvak_feed", Some("alsa_output.b")).as_deref(), Some("alsa_output.b"));
        assert_eq!(restored("kvak_feed", Some("kvak_feed")).as_deref(), Some("alsa_output.a"));
        assert_eq!(restored("kvak_feed.monitor", None).as_deref(), Some("alsa_output.a"));
    }

    #[test]
    fn descriptions_are_double_quoted() {
        assert_eq!(sink_args()[2], "sink_properties=\"device.description='Kvak Feed'\"");
        assert_eq!(source_args()[3], "source_properties=\"device.description='Kvak Microphone'\"");
    }

    #[test]
    fn readers_of_our_microphone() {
        let sources =
            "55\tkvak_feed.monitor\tPipeWire\n57\tkvak_microphone\tPipeWire\tfloat32le 2ch 48000Hz\n";
        assert_eq!(index_of(sources, SOURCE), Some(57));
        assert_eq!(index_of(sources, "kvak"), None);

        let output = |source: u32, corked: bool, method: &str, properties: &str| {
            format!(
                r#"{{"index":1,"source":{source},"corked":{corked},"resample_method":"{method}","properties":{{{properties}}}}}"#
            )
        };
        let discord = r#""application.name":"WEBRTC VoiceEngine","application.process.binary":"Discord","application.process.id":"10""#;
        let list = [
            output(57, false, "n/a", discord),
            output(57, false, "n/a", r#""application.name":"Google Chrome input""#),
            output(57, false, "n/a", ""),
            output(57, true, "n/a", r#""application.name":"на паузе""#),
            output(57, false, "peaks", r#""application.name":"индикатор""#),
            output(57, false, "n/a", r#""application.name":"pavucontrol","media.name":"Peak detect""#),
            output(57, false, "n/a", r#""application.name":"kvak","application.process.id":"42""#),
            output(55, false, "n/a", r#""application.name":"сам remap-source""#),
        ];
        let found = readers(&format!("[{}]", list.join(",")), 57, 42);
        assert_eq!(found, [Some("Discord".into()), Some("Google Chrome".into()), None]);
        assert!(any("[{}]") && !any("[]") && !any("") && !any("не json"));
    }
}
