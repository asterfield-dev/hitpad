// SPDX-License-Identifier: Apache-2.0
//! A check of `shell` on a plain window of its own: `cargo run --example shell -- <what>`.
//!
//! - `main`: the main window, `main dark` and `main light` in the given theme;
//! - `mini`: the panel by the icon, closes when it loses focus;
//! - `ears`: who listens to the virtual microphone, once a second.
//!
//! A number in the arguments: after how many seconds to quit (20), `dock`: with an icon in the Dock.
//! The commands from standard input are listed in `command`.

#[path = "../src/shell/mod.rs"]
#[allow(dead_code)] // The example does not call everything.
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
        in property <string> title-now: "hitpad";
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
                    clicked => { root.note("empty spot " + self.mouse-x / 1px + "," + self.mouse-y / 1px); }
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
                    text: "search";
                    changed has-focus => { root.note(self.has-focus ? "focus in" : "focus out"); }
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
                    clicked => { root.note("button"); }
                    moved => { root.note("button dragged"); }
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
        title: "hitpad mini";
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
            TouchArea { clicked => { root.note("tile"); } }
        }
    }

    export component Tray inherits SystemTrayIcon {
        callback hit;
        in property <image> drawn;
        icon: root.drawn.width > 0 ? root.drawn : @image-url("../ui/tray-dark.png");
        tooltip: "hitpad: shell check";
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
    Timer::single_shot(Duration::from_secs(quit_after), || slint::quit_event_loop().expect("the loop runs"));
    app.start(what == "mini", !light);
    slint::run_event_loop_until_quit()?;
    Ok(())
}

/// `dock`: a usual program with an icon in the Dock, like hitpad with its window open.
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
        self.tray.show().expect("icon");
        shell::dress_tray();
        println!("tray present: {}", shell::has_tray());
        self.main.on_note(|text| println!("main: {text}"));
        self.mini.on_note(|text| println!("panel: {text}"));

        let weak = self.main.as_weak();
        self.main.on_double_clicked(move || {
            println!("double click");
            weak.unwrap().window().with_winit_window(shell::title_double_click);
        });
        let weak = self.main.as_weak();
        self.main.window().on_winit_window_event(move |_, event| {
            if let WindowEvent::Focused(focused) = event {
                println!("main focused: {focused}");
            }
            if let WindowEvent::Resized(size) = event {
                let main = weak.unwrap();
                let lead = main.window().with_winit_window(shell::lead).unwrap_or(0.0);
                main.set_lead(lead);
                println!("size {size:?}, indent {lead}");
            }
            EventResult::Propagate
        });
        let weak = self.mini.as_weak();
        // The first thing winit sends after creating a window is Focused(false): that is not a loss of focus.
        let had = std::cell::Cell::new(false);
        self.mini.window().on_winit_window_event(move |_, event| {
            if let WindowEvent::ThemeChanged(theme) = event {
                println!("panel: theme {theme:?}");
            }
            if let WindowEvent::Focused(focused) = event {
                println!("panel focused: {focused}");
                if had.replace(*focused) && !focused {
                    let weak = weak.clone();
                    Timer::single_shot(Duration::ZERO, move || weak.unwrap().hide().expect("window"));
                }
            }
            EventResult::Propagate
        });
        let weak = self.mini.as_weak();
        self.tray.on_hit(move || {
            let anchor = shell::tray_clicked();
            println!("click on the icon: {anchor:?}");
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
        "both" => main.show().expect("show"),
        "lead" => {
            let lead = main.window().with_winit_window(shell::lead).unwrap_or(-1.0);
            println!("indent {lead}, full screen {}", main.window().is_fullscreen());
        }
        "raise" => _ = main.window().with_winit_window(|w| w.focus_window()),
        "zoom" => _ = main.window().with_winit_window(shell::title_double_click),
        "tray" => open_mini(mini.clone_strong(), shell::tray_corner()),
        "body" => mini.set_body(number(1)),
        "focus" => _ = mini.window().with_winit_window(shell::focus_mini),
        "esc" => mini.hide().expect("the window exists"),
        // The panel is created and destroyed on every opening.
        "churn" => churn(number(1) as u32),
        #[cfg(target_os = "macos")]
        "theme" => {
            use objc2_app_kit::{NSAppearance, NSApplication};
            let name = objc2_foundation::NSString::from_str(words[1]);
            let main = objc2::MainThreadMarker::new().expect("the main thread");
            NSApplication::sharedApplication(main)
                .setAppearance(NSAppearance::appearanceNamed(&name).as_deref());
        }
        #[cfg(target_os = "macos")]
        "tile" => press(&ns_window(3, "hitpad mini").expect("panel"), (100.0, 100.0), false, 1),
        #[cfg(target_os = "macos")]
        "tray-press" => {
            let main = objc2::MainThreadMarker::new().expect("the main thread");
            let windows = objc2_app_kit::NSApplication::sharedApplication(main).windows();
            let icon = windows.iter().find(|w| w.level() == 25 && w.frame().origin.y > 0.0).expect("icon");
            println!("icon: {:?} «{}»", icon.frame(), icon.title());
            press(&icon, (17.0, 16.0), words.get(1) == Some(&"right"), 1);
        }
        #[cfg(target_os = "macos")]
        "press" => {
            let clicks = words.get(3).and_then(|n| n.parse().ok()).unwrap_or(1);
            press(&ns_window(0, "hitpad").expect("win"), (number(1).into(), number(2).into()), false, clicks);
        }
        "quit" => slint::quit_event_loop().expect("the loop runs"),
        other => println!("unknown: {other}"),
    }
}

fn churn(left: u32) {
    let mini = shell::mini(Mini::new).expect("panel");
    let task = async move {
        let window = mini.window().winit_window().await.expect("winit window");
        shell::dress_mini(&window);
        drop(window);
        mini.show().expect("show");
        Timer::single_shot(Duration::from_millis(30), move || {
            mini.hide().expect("the window exists");
            drop(mini);
            if left > 1 { churn(left - 1) } else { println!("all panels closed") }
        });
    };
    slint::spawn_local(task).expect("the loop runs");
}

/// The winit window appears neither in `new()` nor in `show()` but on the next turn of the loop.
fn open_main(main: Main, dark: bool) {
    println!("winit window right after new(): {}", main.window().has_winit_window());
    let task = async move {
        let window = main.window().winit_window().await.expect("winit window");
        shell::dress_main(&window);
        shell::tint(&window, dark, if dark { [0x17, 0x18, 0x1b] } else { [0xf4, 0xf4, 0xf6] });
        main.set_lead(shell::lead(&window));
        println!("indent {}", shell::lead(&window));
        drop(window);
        main.show().expect("show");
    };
    slint::spawn_local(task).expect("the loop runs");
}

fn open_mini(mini: Mini, anchor: shell::Anchor) {
    let task = async move {
        let window = mini.window().winit_window().await.expect("winit window");
        shell::dress_mini(&window);
        mini.set_corner(shell::MINI_CORNER);
        let at = shell::place(&anchor, &window);
        println!("anchor {anchor:?}\nsize {:?}, place {at:?}", window.outer_size());
        if let Some(at) = at {
            window.set_outer_position(at);
        }
        println!("after set {:?}", window.outer_position());
        mini.show().expect("show");
        println!("after show {:?}", window.outer_position());
    };
    slint::spawn_local(task).expect("the loop runs");
}

/// A click past the mouse: the same events the system puts into the queue of the app.
/// `at`: from the top left corner of the window.
#[cfg(target_os = "macos")]
fn press(window: &objc2_app_kit::NSWindow, at: (f64, f64), right: bool, clicks: isize) {
    use objc2::rc::Retained;
    use objc2::{ClassType, MainThreadMarker, msg_send};
    use objc2_app_kit::{NSApplication, NSEvent, NSEventModifierFlags, NSEventType};
    use objc2_foundation::{NSObject, NSPoint, NSProcessInfo};

    let app = NSApplication::sharedApplication(MainThreadMarker::new().expect("the main thread"));
    let kinds = if right {
        [NSEventType::RightMouseDown, NSEventType::RightMouseUp]
    } else {
        [NSEventType::LeftMouseDown, NSEventType::LeftMouseUp]
    };
    let point = NSPoint::new(at.0, window.frame().size.height - at.1);
    for count in 1..=clicks {
        for kind in kinds {
            // SAFETY: the signature is from NSEvent.h; a graphics context has long not been needed.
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
            app.postEvent_atStart(&event.expect("event"), false);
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
        let found = hitpad_platform::virtual_mic::listeners();
        println!("{found:?} in {:?}", start.elapsed());
        std::thread::sleep(Duration::from_secs(1));
    }
}
