//! Публичный API. Сам ничего не делает: раздаёт поручения двум потокам и
//! читает атомики.

use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::{Builder, JoinHandle};

use kvak_dsp::ring::ring;

use crate::control::{self, Control};
use crate::deck::{self, Deck};
use crate::devices;
use crate::mixer::Mixer;
use crate::pump::Core;
use crate::shared::{Handoff, Shared};
use crate::{Devices, EngineConfig, MixParams, Press, Snapshot, Voice};

pub struct Engine {
    shared: Arc<Shared>,
    deck: Sender<deck::Msg>,
    control: Sender<control::Msg>,
    /// Последние настройки микса: чтобы не будить потоки по пустякам.
    mix: Mutex<MixParams>,
    threads: Vec<JoinHandle<()>>,
}

impl Engine {
    /// Не падает: проблемы видны в `snapshot().health`.
    pub fn start(cfg: EngineConfig) -> Engine {
        let mix = cfg.mix;
        let shared = Arc::new(Shared::new(&mix));
        let (cmd_tx, cmd_rx) = ring(128);
        let (trash_tx, trash_rx) = ring(256);
        let (patch_tx, patch_rx) = ring(32);
        let mixer = Mixer::new(shared.clone(), cmd_rx, trash_tx);
        let core = Arc::new(Handoff::new(Core::new(shared.clone(), mixer, patch_rx)));

        let (deck_tx, deck_inbox) = channel();
        let (control_tx, control_inbox) = channel();
        let deck = Deck::new(shared.clone(), cmd_tx, trash_rx);
        let control =
            Control::new(cfg, shared.clone(), core.clone(), patch_tx, deck_tx.clone(), control_tx.clone());
        let threads = [
            Builder::new().name("kvak-control".into()).spawn(move || control.run(control_inbox)),
            Builder::new().name("kvak-io".into()).spawn(move || deck.run(deck_inbox, core)),
        ];
        Engine {
            shared,
            deck: deck_tx,
            control: control_tx,
            mix: Mutex::new(mix),
            threads: threads.into_iter().flatten().collect(),
        }
    }

    /// Пересобирает только то, что изменилось.
    pub fn configure(&self, cfg: EngineConfig) {
        self.set_mix(cfg.mix);
        let _ = self.control.send(control::Msg::Configure(Box::new(cfg)));
    }

    /// Дёшево, можно на каждое движение ползунка.
    pub fn set_mix(&self, mix: MixParams) {
        let mut old = self.mix.lock().unwrap_or_else(|e| e.into_inner());
        self.shared.mix.store(&mix);
        // От этого зависит, какие устройства держать открытыми.
        let duck_self = |m: &MixParams| m.duck_monitor && m.duck.enabled;
        if old.hear_mix != mix.hear_mix || duck_self(&old) != duck_self(&mix) {
            let _ = self.control.send(control::Msg::Poke);
        }
        *old = mix;
    }

    pub fn trigger(&self, voice: Voice, press: Press) {
        if press == Press::Down {
            let _ = self.control.send(control::Msg::Wake);
        }
        let _ = self.deck.send(deck::Msg::Press(Box::new(voice), press));
    }

    /// Меняет громкость, фейды, обрезку и повтор у голосов с тем же `id` и
    /// `route`.
    pub fn update(&self, voice: Voice) {
        let _ = self.deck.send(deck::Msg::Update(Box::new(voice)));
    }

    /// Если звук играет в несколько слоёв, перематывает последний.
    pub fn seek(&self, id: u32, frame: u64) {
        let _ = self.deck.send(deck::Msg::Seek(id, frame));
    }

    pub fn stop(&self, id: u32) {
        let _ = self.deck.send(deck::Msg::Stop(id));
    }

    pub fn stop_all(&self) {
        let _ = self.deck.send(deck::Msg::StopAll);
    }

    /// Держать микрофон открытым ради индикаторов в настройках.
    pub fn probe(&self, on: bool) {
        let _ = self.control.send(control::Msg::Probe(on));
    }

    /// Измеряет громкость голоса, пока включено, но не дольше 30 с. Результат
    /// появляется в `snapshot().voice_lufs` после выключения.
    pub fn calibrate(&self, on: bool) {
        let _ = self.deck.send(deck::Msg::Calibrate(on));
        let _ = self.control.send(control::Msg::Calibrate(on));
    }

    /// Аудиопоток не задерживает, можно звать на каждый кадр интерфейса.
    pub fn snapshot(&self) -> Snapshot {
        self.shared.snapshot()
    }

    pub fn devices() -> Devices {
        devices::all()
    }

    /// Сколько раз не хватило данных от микрофона и в наушниках. Для отладки.
    #[doc(hidden)]
    pub fn gaps(&self) -> [u32; 2] {
        [0, 1].map(|i| self.shared.gaps[i].load(Relaxed))
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.control.send(control::Msg::Quit);
        let _ = self.deck.send(deck::Msg::Quit);
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}
