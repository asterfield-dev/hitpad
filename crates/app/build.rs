// SPDX-License-Identifier: Apache-2.0
use slint_build::{CompilerConfiguration, DefaultTranslationContext};

fn main() {
    let config = CompilerConfiguration::new()
        // The style is set by hand so that menus and tooltips look the same on all three systems.
        .with_style("fluent".into())
        // Slint takes the look of the context menu and tooltips from here, not its own.
        .with_include_paths(vec!["ui/style".into()])
        .with_bundled_translations("lang")
        .with_default_translation_context(DefaultTranslationContext::None);
    slint_build::compile_with_config("ui/app.slint", config).expect("the interface did not compile");

    languages();
    if env("CARGO_CFG_TARGET_OS") == "windows" {
        windows_resources();
    }
}

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_default()
}

/// The list of languages comes from the translation files: put in a new .po and it is already
/// in the settings. The name of a language in itself is in the X-Language-Name header.
fn languages() {
    println!("cargo:rerun-if-changed=lang");
    let mut list = vec![("English".to_owned(), "en".to_owned())];
    for entry in std::fs::read_dir("lang").expect("no lang folder").flatten() {
        let file = entry.path().join("LC_MESSAGES/hitpad.po");
        let Ok(text) = std::fs::read_to_string(&file) else { continue };
        println!("cargo:rerun-if-changed={}", file.display());
        let name = text.lines().find_map(|l| l.strip_prefix("\"X-Language-Name: ")?.strip_suffix("\\n\""));
        let name = name.unwrap_or_else(|| panic!("no X-Language-Name in {}", file.display()));
        list.push((name.to_owned(), entry.file_name().into_string().expect("language code")));
    }
    list.sort();
    let rows: String = list.iter().map(|(name, code)| format!("    ({code:?}, {name:?}),\n")).collect();
    let code = format!(
        "/// Code and name in the language itself.\npub const LANGUAGES: &[(&str, &str)] = &[\n{rows}];\n"
    );
    std::fs::write(format!("{}/languages.rs", env("OUT_DIR")), code)
        .expect("cannot write the list of languages");
}

/// The icon, the version and the manifest inside hitpad.exe.
fn windows_resources() {
    let asset = |name: &str| {
        let path = format!("{}/../../assets/{name}", env("CARGO_MANIFEST_DIR"));
        println!("cargo:rerun-if-changed={path}");
        path
    };
    let result = winresource::WindowsResource::new()
        .set_icon(&asset("icon.ico"))
        .set_manifest_file(&asset("windows/hitpad.manifest"))
        .set("CompanyName", "Asterfield")
        .set("LegalCopyright", "Copyright 2026 Asterfield")
        .set("OriginalFilename", "hitpad.exe")
        .compile_for("hitpad");
    match result {
        // `cargo check` for msvc on a Mac or Linux: llvm-rc may be missing, and no finished
        // program comes out of this anyway.
        Err(error) if env("CARGO_CFG_TARGET_ENV") == "msvc" && !cfg!(windows) => {
            println!("cargo:warning=hitpad.exe will have no icon and no manifest: {error}");
        }
        result => result.expect("the Windows resources did not build"),
    }
}
