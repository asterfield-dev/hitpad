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
}
