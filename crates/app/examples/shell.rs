//! Проверка `shell` на своём простом окне: `cargo run --example shell -- <что>`.
//!
//! - `main`: главное окно, `main dark` и `main light` в заданной теме;
//! - `mini`: панель у значка, закрывается, потеряв фокус;
//! - `ears`: кто слушает виртуальный микрофон, раз в секунду.
//!
//! Число в аргументах: через сколько секунд выйти (20), `dock`: со значком в Dock.
//! Команды со стандартного ввода перечислены в `command`.

#[path = "../src/shell/mod.rs"]
#[allow(dead_code)] // Пример зовёт не всё.
mod shell;

use std::io::BufRead;
use std::time::Duration;

use slint::winit_030::winit::event::WindowEvent;
use slint::winit_030::{EventResult, WinitWindowAccessor};
use slint::{ComponentHandle, Timer};

slint::slint! {
    #[edition = "1.19"]

    export component Main inherits Window {
        in property <length> lead;
        in property <bool> dark: true;
        in property <string> title-now: "kvak";
        callback note(string);
        callback double-clicked;
        title: root.title-now;
        preferred-width: 900px;
        preferred-height: 600px;
        min-width: 640px;
        min-height: 420px;
        background: root.dark ? #17181b : #f4f4f6;

        bar := Rectangle {
            y: 0;
            height: 52px;
            background: root.dark ? #202226 : #e6e7ea;
            WindowMoveArea {
                TouchArea {
                    clicked => { root.note("пустое место " + self.mouse-x / 1px + "," + self.mouse-y / 1px); }
                    double-clicked => { root.double-clicked(); }
                }
            }
            Rectangle {
                x: root.lead;
                width: 200px;
                height: 32px;
                border-radius: 8px;
                background: root.dark ? #33363c : #ffffff;
                field := TextInput {
                    x: 8px;
                    width: parent.width - 16px;
                    vertical-alignment: center;
                    color: root.dark ? white : black;
                    text: "поиск";
                    changed has-focus => { root.note(self.has-focus ? "поле в фокусе" : "поле без фокуса"); }
                }
            }
            Rectangle {
                x: parent.width - 120px;
                y: 2px;
                width: 100px;
                height: 48px;
                border-radius: 8px;
                background: area.pressed ? #3c7 : #5865f2;
                area := TouchArea {
                    clicked => { root.note("кнопка"); }
                    moved => { root.note("кнопка тянется"); }
                }
            }
        }
        Rectangle {
            y: 25.5px;
            height: 1px;
            background: #ff000080;
        }
    }

    export component Mini inherits Window {
        in property <length> body: 300px;
        callback note(string);
        title: "kvak mini";
        no-frame: true;
        always-on-top: true;
        background: transparent;
        width: 320px;
        height: root.body;
        in property <length> corner;
        Rectangle {
            background: #202226;
            Rectangle { y: 0; height: 40px; background: #33363c; }
            Rectangle {
                border-radius: root.corner;
                border-width: 1px;
                border-color: #5865f2;
            }
            TouchArea { clicked => { root.note("плитка"); } }
        }
    }

    export component Tray inherits SystemTrayIcon {
        callback hit;
        in property <image> drawn;
        icon: root.drawn.width > 0 ? root.drawn : @image-url("../ui/tray-dark.png");
        tooltip: "kvak: проверка shell";
        clicked => { root.hit(); }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let what = args.first().map_or("main", String::as_str);
    if what == "ears" {
        return ears();
    }
    backend(args.iter().any(|a| a == "dock"))?;
    let light = args.iter().any(|a| a == "light");
    let app = Checks { main: Main::new()?, mini: shell::mini(Mini::new)?, tray: Tray::new()? };
    app.main.set_dark(!light);
    let quit_after = args.iter().find_map(|a| a.parse().ok()).unwrap_or(20);
    Timer::single_shot(Duration::from_secs(quit_after), || slint::quit_event_loop().expect("цикл идёт"));
    app.start(what == "mini", !light);
    slint::run_event_loop_until_quit()?;
    Ok(())
}

/// `dock`: обычная программа со значком в Dock, как kvak с открытым окном.
fn backend(dock: bool) -> Result<(), slint::PlatformError> {
    let backend = slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name("software".into())
        .with_winit_window_attributes_hook(shell::attributes);
    #[cfg(not(target_os = "macos"))]
    let _ = dock;
    #[cfg(target_os = "macos")]
    let backend = {
        use slint::winit_030::{SlintEvent, winit};
        use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
        let mut events = winit::event_loop::EventLoop::<SlintEvent>::with_user_event();
        let policy = if dock { ActivationPolicy::Regular } else { ActivationPolicy::Accessory };
        events.with_activate_ignoring_other_apps(false).with_activation_policy(policy);
        backend.with_winit_event_loop_builder(events)
    };
    backend.select()
}

struct Checks {
    main: Main,
    mini: Mini,
    tray: Tray,
}

impl Checks {
    fn start(&self, mini: bool, dark: bool) {
        let weak = self.tray.as_weak();
        shell::tray_icon(move |icon| weak.unwrap().set_drawn(icon));
        self.tray.show().expect("значок");
        shell::dress_tray();
        println!("трей есть: {}", shell::has_tray());
        self.main.on_note(|text| println!("главное: {text}"));
        self.mini.on_note(|text| println!("панель: {text}"));

        let weak = self.main.as_weak();
        self.main.on_double_clicked(move || {
            println!("двойной щелчок");
            weak.unwrap().window().with_winit_window(shell::title_double_click);
        });
        let weak = self.main.as_weak();
        self.main.window().on_winit_window_event(move |_, event| {
            if let WindowEvent::Focused(focused) = event {
                println!("главное в фокусе: {focused}");
            }
            if let WindowEvent::Resized(size) = event {
                let main = weak.unwrap();
                let lead = main.window().with_winit_window(shell::lead).unwrap_or(0.0);
                main.set_lead(lead);
                println!("размер {size:?}, отступ {lead}");
            }
            EventResult::Propagate
        });
        let weak = self.mini.as_weak();
        // Первым после создания окна winit присылает Focused(false): это не потеря фокуса.
        let had = std::cell::Cell::new(false);
        self.mini.window().on_winit_window_event(move |_, event| {
            if let WindowEvent::ThemeChanged(theme) = event {
                println!("панель: тема {theme:?}");
            }
            if let WindowEvent::Focused(focused) = event {
                println!("панель в фокусе: {focused}");
                if had.replace(*focused) && !focused {
                    let weak = weak.clone();
                    Timer::single_shot(Duration::ZERO, move || weak.unwrap().hide().expect("окно есть"));
                }
            }
            EventResult::Propagate
        });
        let weak = self.mini.as_weak();
        self.tray.on_hit(move || {
            let anchor = shell::tray_clicked();
            println!("щелчок по значку: {anchor:?}");
            open_mini(weak.unwrap(), anchor);
        });
        if mini {
            open_mini(self.mini.clone_strong(), shell::tray_corner());
        } else {
            open_main(self.main.clone_strong(), dark);
        }
        self.listen();
    }

    fn listen(&self) {
        let (main, mini) = (self.main.as_weak(), self.mini.as_weak());
        std::thread::spawn(move || {
            for line in std::io::stdin().lock().lines().map_while(Result::ok) {
                let (main, mini) = (main.clone(), mini.clone());
                let _ = slint::invoke_from_event_loop(move || command(&line, &main.unwrap(), &mini.unwrap()));
            }
        });
    }
}

fn command(line: &str, main: &Main, mini: &Mini) {
    println!("> {line}");
    let words: Vec<&str> = line.split_whitespace().collect();
    let number = |i: usize| words.get(i).and_then(|w| w.parse::<f32>().ok()).unwrap_or(0.0);
    match words.first().copied().unwrap_or_default() {
        "size" => main.window().set_size(slint::LogicalSize::new(number(1), number(2))),
        "title" => main.set_title_now(words[1].into()),
        "full" => main.window().set_fullscreen(!main.window().is_fullscreen()),
        "both" => main.show().expect("показ"),
        "lead" => {
            let lead = main.window().with_winit_window(shell::lead).unwrap_or(-1.0);
            println!("отступ {lead}, полный экран {}", main.window().is_fullscreen());
        }
        "raise" => _ = main.window().with_winit_window(|w| w.focus_window()),
        "zoom" => _ = main.window().with_winit_window(shell::title_double_click),
        "tray" => open_mini(mini.clone_strong(), shell::tray_corner()),
        "body" => mini.set_body(number(1)),
        "focus" => _ = mini.window().with_winit_window(shell::focus_mini),
        "esc" => mini.hide().expect("окно есть"),
        // Панель создают и уничтожают на каждое открытие.
        "churn" => churn(number(1) as u32),
        #[cfg(target_os = "macos")]
        "theme" => {
            use objc2_app_kit::{NSAppearance, NSApplication};
            let name = objc2_foundation::NSString::from_str(words[1]);
            let main = objc2::MainThreadMarker::new().expect("главный поток");
            NSApplication::sharedApplication(main)
                .setAppearance(NSAppearance::appearanceNamed(&name).as_deref());
        }
        #[cfg(target_os = "macos")]
        "tile" => press(&ns_window(3, "kvak mini").expect("панель"), (100.0, 100.0), false, 1),
        #[cfg(target_os = "macos")]
        "tray-press" => {
            let main = objc2::MainThreadMarker::new().expect("главный поток");
            let windows = objc2_app_kit::NSApplication::sharedApplication(main).windows();
            let icon = windows.iter().find(|w| w.level() == 25 && w.frame().origin.y > 0.0).expect("значок");
            println!("значок: {:?} «{}»", icon.frame(), icon.title());
            press(&icon, (17.0, 16.0), words.get(1) == Some(&"right"), 1);
        }
        #[cfg(target_os = "macos")]
        "press" => {
            let clicks = words.get(3).and_then(|n| n.parse().ok()).unwrap_or(1);
            press(&ns_window(0, "kvak").expect("окно"), (number(1).into(), number(2).into()), false, clicks);
        }
        "quit" => slint::quit_event_loop().expect("цикл идёт"),
        other => println!("не знаю: {other}"),
    }
}

fn churn(left: u32) {
    let mini = shell::mini(Mini::new).expect("панель");
    let task = async move {
        let window = mini.window().winit_window().await.expect("окно winit");
        shell::dress_mini(&window);
        drop(window);
        mini.show().expect("показ");
        Timer::single_shot(Duration::from_millis(30), move || {
            mini.hide().expect("окно есть");
            drop(mini);
            if left > 1 { churn(left - 1) } else { println!("все панели закрыты") }
        });
    };
    slint::spawn_local(task).expect("цикл идёт");
}

/// Окно winit появляется не в `new()` и не в `show()`, а на следующем обороте цикла.
fn open_main(main: Main, dark: bool) {
    println!("окно winit сразу после new(): {}", main.window().has_winit_window());
    let task = async move {
        let window = main.window().winit_window().await.expect("окно winit");
        shell::dress_main(&window);
        shell::tint(&window, dark, if dark { [0x17, 0x18, 0x1b] } else { [0xf4, 0xf4, 0xf6] });
        main.set_lead(shell::lead(&window));
        println!("отступ {}", shell::lead(&window));
        drop(window);
        main.show().expect("показ");
    };
    slint::spawn_local(task).expect("цикл идёт");
}

fn open_mini(mini: Mini, anchor: shell::Anchor) {
    let task = async move {
        let window = mini.window().winit_window().await.expect("окно winit");
        shell::dress_mini(&window);
        mini.set_corner(shell::MINI_CORNER);
        let at = shell::place(&anchor, &window);
        println!("якорь {anchor:?}\nразмер {:?}, место {at:?}", window.outer_size());
        if let Some(at) = at {
            window.set_outer_position(at);
        }
        println!("после set {:?}", window.outer_position());
        mini.show().expect("показ");
        println!("после show {:?}", window.outer_position());
    };
    slint::spawn_local(task).expect("цикл идёт");
}

/// Щелчок в обход мыши: те же события, что система кладёт в очередь приложения.
/// `at`: от левого верхнего угла окна.
#[cfg(target_os = "macos")]
fn press(window: &objc2_app_kit::NSWindow, at: (f64, f64), right: bool, clicks: isize) {
    use objc2::rc::Retained;
    use objc2::{ClassType, MainThreadMarker, msg_send};
    use objc2_app_kit::{NSApplication, NSEvent, NSEventModifierFlags, NSEventType};
    use objc2_foundation::{NSObject, NSPoint, NSProcessInfo};

    let app = NSApplication::sharedApplication(MainThreadMarker::new().expect("главный поток"));
    let kinds = if right {
        [NSEventType::RightMouseDown, NSEventType::RightMouseUp]
    } else {
        [NSEventType::LeftMouseDown, NSEventType::LeftMouseUp]
    };
    let point = NSPoint::new(at.0, window.frame().size.height - at.1);
    for count in 1..=clicks {
        for kind in kinds {
            // SAFETY: сигнатура из NSEvent.h; графический контекст давно не нужен.
            let event: Option<Retained<NSEvent>> = unsafe {
                msg_send![
                    NSEvent::class(),
                    mouseEventWithType: kind,
                    location: point,
                    modifierFlags: NSEventModifierFlags::empty(),
                    timestamp: NSProcessInfo::processInfo().systemUptime(),
                    windowNumber: window.windowNumber(),
                    context: None::<&NSObject>,
                    eventNumber: 0isize,
                    clickCount: count,
                    pressure: 1f32,
                ]
            };
            app.postEvent_atStart(&event.expect("событие"), false);
        }
    }
}

#[cfg(target_os = "macos")]
fn ns_window(level: isize, title: &str) -> Option<objc2::rc::Retained<objc2_app_kit::NSWindow>> {
    let app = objc2_app_kit::NSApplication::sharedApplication(objc2::MainThreadMarker::new()?);
    app.windows().iter().find(|w| w.level() == level && w.title().to_string() == title)
}

fn ears() -> Result<(), Box<dyn std::error::Error>> {
    loop {
        let start = std::time::Instant::now();
        let found = kvak_platform::virtual_mic::listeners();
        println!("{found:?} за {:?}", start.elapsed());
        std::thread::sleep(Duration::from_secs(1));
    }
}
