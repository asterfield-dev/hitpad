//! Команды из консоли: `kvak play «имя»`. Второй экземпляр передаёт команду
//! первому, первый отвечает строкой.

use std::process::ExitCode;
use std::sync::mpsc::sync_channel;
use std::time::Duration;

use kvak_engine::Press;
use kvak_library::model::Sound;
use kvak_platform::instance::{self, Command, Reply, Switch};

use crate::app::App;
use crate::post;

pub fn send(command: &Command) -> ExitCode {
    match instance::send(command) {
        Ok(reply) if reply.ok => {
            if !reply.text.is_empty() {
                println!("{}", reply.text);
            }
            ExitCode::SUCCESS
        }
        Ok(reply) => {
            eprintln!("{}", reply.text);
            ExitCode::FAILURE
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

/// Зовётся из потока сокета: само приложение живёт в главном потоке.
pub fn answer(command: Command) -> Reply {
    let (tx, rx) = sync_channel(1);
    post(move |a| drop(tx.send(a.execute(command))));
    rx.recv_timeout(Duration::from_millis(800)).unwrap_or_else(|_| Reply::error("kvak занят, повторите"))
}

impl App {
    fn execute(&mut self, command: Command) -> Reply {
        match command {
            Command::Add(files) => {
                self.show_window();
                self.import(files.into_iter().map(Into::into).collect());
                Reply::ok("")
            }
            Command::Play(what) => self.with_sound(&what, |a, sound| {
                a.press(sound.id, Press::Down);
                a.press(sound.id, Press::Up);
            }),
            Command::Stop(Some(what)) => self.with_sound(&what, |a, sound| a.engine.stop(sound.id)),
            Command::Stop(None) => {
                self.engine.stop_all();
                Reply::ok("")
            }
            Command::Show => {
                self.show_window();
                Reply::ok("")
            }
            Command::Mic(switch) => {
                self.set_mic(resolve(switch, self.lib.settings.mic_on));
                Reply::ok(on_off(self.lib.settings.mic_on))
            }
            Command::Duck(switch) => {
                self.set_duck(resolve(switch, self.lib.settings.duck));
                Reply::ok(on_off(self.lib.settings.duck))
            }
            Command::List => {
                let line = |s: &Sound| format!("{}\t{}", s.id, s.name);
                Reply::ok(self.lib.sounds().iter().map(line).collect::<Vec<_>>().join("\n"))
            }
            Command::Status => self.status(),
        }
    }

    fn with_sound(&mut self, what: &str, f: impl FnOnce(&mut Self, &Sound)) -> Reply {
        match find(self.lib.sounds(), what).cloned() {
            Some(sound) => {
                f(self, &sound);
                Reply::ok(sound.name)
            }
            None => Reply::error(format!("Нет звука «{what}»")),
        }
    }

    fn status(&self) -> Reply {
        let s = self.engine.snapshot();
        let playing: Vec<&str> =
            s.voices.iter().filter_map(|v| self.lib.get(v.id)).map(|x| x.name.as_str()).collect();
        Reply::ok(format!(
            "mic\t{:?}\nmonitor\t{:?}\nvirtual\t{:?}\nduck\t{:.1} dB\nplaying\t{}",
            s.health.mic,
            s.health.monitor,
            s.health.virtual_out,
            s.duck_db,
            playing.join(", ")
        ))
    }
}

/// По номеру, по точному имени, потом по тому же правилу, что и поиск в окне.
fn find<'a>(sounds: &'a [Sound], what: &str) -> Option<&'a Sound> {
    let what = what.trim();
    let by_id = what.parse().ok().and_then(|id: u32| sounds.iter().find(|s| s.id == id));
    let lower = what.to_lowercase();
    by_id.or_else(|| sounds.iter().find(|s| s.name.to_lowercase() == lower)).or_else(|| {
        let ranked = sounds.iter().filter_map(|s| crate::search::rank(&s.name, what).map(|r| (r, s)));
        ranked.min_by_key(|(rank, _)| *rank).map(|(_, s)| s)
    })
}

fn resolve(switch: Switch, now: bool) -> bool {
    match switch {
        Switch::On => true,
        Switch::Off => false,
        Switch::Toggle => !now,
    }
}

fn on_off(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_by_id_name_and_part() {
        let named = |id, name: &str| Sound { id, name: name.into(), ..Sound::default() };
        let list = [named(1, "Airhorn long"), named(2, "Airhorn"), named(3, "7")];
        let id = |what| find(&list, what).map(|s| s.id);
        assert_eq!(id("2"), Some(2));
        assert_eq!(id("airhorn"), Some(2));
        assert_eq!(id("long"), Some(1));
        assert_eq!(id("7"), Some(3));
        assert_eq!(id("нет такого"), None);
    }
}
