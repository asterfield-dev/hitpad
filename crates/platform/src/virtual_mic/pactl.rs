// SPDX-License-Identifier: Apache-2.0
//! Parsing the output of `pactl` and deciding what to load and unload. No side effects.

pub const SINK: &str = "hitpad_feed";
pub const SOURCE: &str = "hitpad_microphone";

/// A loaded PulseAudio module.
#[derive(Debug, PartialEq, Eq)]
pub struct Module {
    pub id: u32,
    pub name: String,
    pub args: String,
}

/// `pactl list short modules`: "number \t name \t arguments \t".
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

/// All our modules in the order of unloading: first the source, then the sink it stands on.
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

/// Keeps one good module of each kind and unloads the extra ones.
pub fn plan(modules: &[Module]) -> Plan {
    let sink = modules.iter().find(|m| is_our_sink(m)).map(|m| m.id);
    // A source with no sink or on a foreign monitor is useless.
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

/// For PulseAudio: its null-sink makes sound for two seconds ahead while nobody plays into it. Who
/// begins to listen then hears nothing until they have passed. With this it is 50 ms.
pub const SHORT_BLOCKS: &str = "norewinds=1";

pub fn sink_args() -> [String; 3] {
    ["module-null-sink".into(), format!("sink_name={SINK}"), properties_arg("sink_properties", "Hitpad Feed")]
}

pub fn source_args() -> [String; 4] {
    [
        "module-remap-source".into(),
        format!("source_name={SOURCE}"),
        format!("master={SINK}.monitor"),
        properties_arg("source_properties", "Hitpad Microphone"),
    ]
}

/// A space needs two layers of quotes: parsing of the module arguments removes the outer ones
/// (pa_modargs, module_args_add_props), parsing of the property list the inner ones.
fn properties_arg(key: &str, description: &str) -> String {
    format!("{key}=\"device.description='{description}'\"")
}

/// The line "Default Sink: name" from `pactl info` (with LC_ALL=C).
pub fn info_field<'a>(info: &'a str, key: &str) -> Option<&'a str> {
    let value = info.lines().find_map(|line| line.strip_prefix(key)?.strip_prefix(':'))?.trim();
    (!value.is_empty()).then_some(value)
}

pub fn is_ours_device(name: &str) -> bool {
    // The monitor of our sink must not become the default microphone either.
    name == SINK || name == SOURCE || name == format!("{SINK}.monitor")
}

/// What to put back as the default if our device became it after loading.
/// `list`: the output of `pactl list short sinks` or `sources`.
pub fn restore_default(current: Option<&str>, previous: Option<&str>, list: &str) -> Option<String> {
    if !current.is_some_and(is_ours_device) {
        return None;
    }
    if let Some(previous) = previous.filter(|name| !is_ours_device(name)) {
        return Some(previous.into());
    }
    // The previous one was ours too (left after a crash): take the first real one.
    list.lines()
        .filter_map(|line| line.split('\t').nth(1))
        .find(|name| !is_ours_device(name) && !name.ends_with(".monitor"))
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = "1\tmodule-device-restore\t\t\n\
        20\tmodule-null-sink\tsink_name=other sink_properties=device.description=X\t\n\
        21\tmodule-null-sink\tsink_name=hitpad_feed sink_properties=\"device.description='Hitpad Feed'\"\t\n\
        22\tmodule-remap-source\tsource_name=hitpad_microphone master=hitpad_feed.monitor\t\n\
        536870913\tmodule-null-sink\tsink_name=hitpad_feed\n\
        23\tmodule-remap-source\tsource_name=hitpad_microphone master=alsa_input.usb\t\n\
        24\tmodule-remap-source\tsource_name=hitpad_microphone2 master=hitpad_feed.monitor\t\n\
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
        let modules = parse_modules(
            "5\tmodule-remap-source\tsource_name=hitpad_microphone master=hitpad_feed.monitor\n",
        );
        assert_eq!(plan(&modules), Plan { unload: vec![5], load_sink: true, load_source: true });
    }

    /// The module of a server that knows the argument and of one that does not.
    #[test]
    fn our_sink_is_known_with_and_without_short_blocks() {
        let args = sink_args()[1..].join(" ");
        for args in [args.clone(), format!("{args} {SHORT_BLOCKS}")] {
            let modules = parse_modules(&format!("5\tmodule-null-sink\t{args}\t\n"));
            assert_eq!(plan(&modules), Plan { load_source: true, ..Plan::default() }, "{args}");
        }
    }

    #[test]
    fn info_and_defaults() {
        let info = "Server Name: x\nDefault Sink: hitpad_feed\nDefault Source: alsa_input.a\n";
        assert_eq!(info_field(info, "Default Sink"), Some("hitpad_feed"));
        assert_eq!(info_field(info, "Default Source"), Some("alsa_input.a"));
        assert_eq!(info_field("", "Default Sink"), None);

        let sinks = "1\thitpad_feed\tmodule\n2\talsa_output.a\tmodule\n";
        let restored = |current, previous| restore_default(Some(current), previous, sinks);
        assert_eq!(restored("alsa_output.b", Some("alsa_output.a")), None);
        assert_eq!(restored("hitpad_feed", Some("alsa_output.b")).as_deref(), Some("alsa_output.b"));
        assert_eq!(restored("hitpad_feed", Some("hitpad_feed")).as_deref(), Some("alsa_output.a"));
        assert_eq!(restored("hitpad_feed.monitor", None).as_deref(), Some("alsa_output.a"));
    }

    #[test]
    fn descriptions_are_double_quoted() {
        assert_eq!(sink_args()[2], "sink_properties=\"device.description='Hitpad Feed'\"");
        assert_eq!(source_args()[3], "source_properties=\"device.description='Hitpad Microphone'\"");
    }
}
