use slint_build::{CompilerConfiguration, DefaultTranslationContext};

fn main() {
    let config = CompilerConfiguration::new()
        // Стиль задан явно, чтобы меню и подсказки были одинаковыми на трёх ОС.
        .with_style("fluent".into())
        // Отсюда Slint берёт вид контекстного меню и подсказок вместо своего.
        .with_include_paths(vec!["ui/style".into()])
        .with_bundled_translations("lang")
        .with_default_translation_context(DefaultTranslationContext::None);
    slint_build::compile_with_config("ui/app.slint", config).expect("не собрался интерфейс");

    languages();
    if env("CARGO_CFG_TARGET_OS") == "windows" {
        windows_resources();
    }
}

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_default()
}

/// Список языков собирается из файлов перевода: положил новый .po, и он уже в
/// настройках. Название языка на нём самом лежит в заголовке X-Language-Name.
fn languages() {
    println!("cargo:rerun-if-changed=lang");
    let mut list = vec![("English".to_owned(), "en".to_owned())];
    for entry in std::fs::read_dir("lang").expect("нет папки lang").flatten() {
        let file = entry.path().join("LC_MESSAGES/kvak.po");
        let Ok(text) = std::fs::read_to_string(&file) else { continue };
        println!("cargo:rerun-if-changed={}", file.display());
        let name = text.lines().find_map(|l| l.strip_prefix("\"X-Language-Name: ")?.strip_suffix("\\n\""));
        let name = name.unwrap_or_else(|| panic!("нет X-Language-Name в {}", file.display()));
        list.push((name.to_owned(), entry.file_name().into_string().expect("код языка")));
    }
    list.sort();
    let rows: String = list.iter().map(|(name, code)| format!("    ({code:?}, {name:?}),\n")).collect();
    let code =
        format!("/// Код и название на самом языке.\npub const LANGUAGES: &[(&str, &str)] = &[\n{rows}];\n");
    std::fs::write(format!("{}/languages.rs", env("OUT_DIR")), code).expect("не записался список языков");
}

/// Иконка, версия и манифест внутри kvak.exe.
fn windows_resources() {
    let asset = |name: &str| {
        let path = format!("{}/../../assets/{name}", env("CARGO_MANIFEST_DIR"));
        println!("cargo:rerun-if-changed={path}");
        path
    };
    let result = winresource::WindowsResource::new()
        .set_icon(&asset("icon.ico"))
        .set_manifest_file(&asset("windows/kvak.manifest"))
        .set("CompanyName", "Asterfield")
        .set("LegalCopyright", "Copyright 2026 Asterfield")
        .set("OriginalFilename", "kvak.exe")
        .compile_for("kvak");
    match result {
        // `cargo check` для msvc на Маке или Linux: llvm-rc может не быть, а готовая
        // программа отсюда не выходит.
        Err(error) if env("CARGO_CFG_TARGET_ENV") == "msvc" && !cfg!(windows) => {
            println!("cargo:warning=kvak.exe будет без иконки и манифеста: {error}");
        }
        result => result.expect("не собрались ресурсы Windows"),
    }
}
