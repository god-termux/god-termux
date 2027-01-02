//! A run owns its original PTY id. Dropping the sender interrupts delays as well as loops.
use crate::{
    encode_key_combo, lock,
    macros::{MacroStep, Mode},
    KeyOutput, Shared,
};
use std::{
    collections::HashMap,
    sync::{
        mpsc::{self, RecvTimeoutError},
    },
    time::Duration,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger {
    /// Касание: запускает так, как выбрано у макроса, а работающий останавливает.
    Tap,
    /// Палец задержали и отпустили.
    Hold,
    Release,
    /// Один проход, даже если макрос идёт по кругу.
    Once,
}

#[derive(Default)]
pub struct Player {
    runs: HashMap<usize, Run>,
    serial: u64,
}
struct Run {
    serial: u64,
    session: u64,
    mode: Mode,
    _cancel: mpsc::Sender<()>,
}

impl Player {
    #[cfg(test)]
    pub fn is_playing(&self) -> bool {
        !self.runs.is_empty()
    }
    pub fn active(&self, index: usize) -> bool {
        self.runs.contains_key(&index)
    }
    pub fn stop(&mut self) {
        self.runs.clear();
    }
    pub fn stop_repeats(&mut self) {
        self.runs.retain(|_, r| r.mode == Mode::Once);
    }
    pub fn closed(&mut self, id: u64) {
        self.runs.retain(|_, r| r.session != id);
    }
    /// Что начать по этому касанию. Работающий макрос оно только останавливает.
    fn gesture(&mut self, i: usize, trigger: Trigger, mode: Mode) -> Option<Mode> {
        if trigger == Trigger::Release {
            if self.runs.get(&i).is_some_and(|r| r.mode == Mode::Hold) {
                self.runs.remove(&i);
            }
            return None;
        }
        if self.runs.remove(&i).is_some() {
            return None;
        }
        Some(match trigger {
            Trigger::Tap if mode == Mode::Loop => Mode::Loop,
            Trigger::Hold => mode,
            _ => Mode::Once,
        })
    }
}

pub fn start(core: &Shared, index: usize, trigger: Trigger) {
    let active = lock(core).sessions.active().map_or(0, |s| s.id);
    start_in(core, active, index, trigger);
}

/// Запускает макрос в этом сеансе, даже если на телефоне открыт другой.
pub fn start_in(core: &Shared, session: u64, index: usize, trigger: Trigger) {
    let mut c = lock(core);
    let target = c.sessions.by_id(session);
    let book = if target.is_some_and(|s| s.window.is_some()) { &c.config.window_macros } else { &c.config.macros }.clone();
    let Some(button) = book.items.get(index) else { return };
    let sid = target.filter(|s| s.running).map(|s| s.id);
    let p = &mut c.player;
    let Some(mode) = p.gesture(index, trigger, button.mode) else {
        c.repaint();
        return;
    };
    let Some(sid) = sid else { return };
    if let Err(e) = book.validate(index) {
        drop(c);
        return crate::jni_bridge::toast(&e);
    }
    p.serial += 1;
    let serial = p.serial;
    let (tx, rx) = mpsc::channel();
    p.runs.insert(
        index,
        Run {
            serial,
            session: sid,
            mode,
            _cancel: tx,
        },
    );
    c.repaint();
    drop(c);
    let shared = core.clone();
    let spawned = std::thread::Builder::new()
        .name("macro".into())
        .spawn(move || {
            let wait = |ms| {
                matches!(
                    rx.recv_timeout(Duration::from_millis(ms)),
                    Err(RecvTimeoutError::Timeout)
                )
            };
            loop {
                let complete = book.play(index, |step| {
                    if let MacroStep::DelayMs(ms) = step {
                        return wait(ms);
                    }
                    if step == MacroStep::Prompt {
                        // Оболочка узнаёт о команде не сразу, поэтому сначала пауза.
                        let mut pause = 250;
                        loop {
                            if !wait(pause) {
                                return false;
                            }
                            pause = 100;
                            let c = lock(&shared);
                            match c.sessions.by_id(sid).filter(|s| s.running && !c.quit) {
                                Some(s) if s.command_running() => {}
                                s => return s.is_some(),
                            }
                        }
                    }
                    // Android may need its UI thread. Never wait for it with Core locked.
                    let clip = matches!(step, MacroStep::Clipboard).then(crate::android::get_clipboard);
                    let mut c = lock(&shared);
                    if c.quit || !matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)) {
                        return false;
                    }
                    let Some(s) = c.sessions.by_id_mut(sid).filter(|s| s.running) else {
                        return false;
                    };
                    match step {
                        MacroStep::Text(t) => s.send_bytes(t.as_bytes()),
                        MacroStep::Key(k) if s.window.is_some() => s.press_in_window(&k),
                        MacroStep::Key(k) => {
                            for out in encode_key_combo(
                                &terminal_key(k),
                                s.parser.screen().application_cursor(),
                            ) {
                                if let KeyOutput::Bytes(bytes) = out {
                                    s.send_bytes(&bytes);
                                }
                            }
                        }
                        MacroStep::Clipboard => s.paste_text(clip.as_deref().unwrap_or_default()),
                        MacroStep::DelayMs(_) | MacroStep::Prompt => unreachable!(),
                    }
                    c.repaint();
                    true
                });
                if !complete
                    || mode == Mode::Once
                    || !wait(if mode == Mode::Hold { 120 } else { 250 })
                {
                    break;
                }
            }
            let mut c = lock(&shared);
            if c.player
                .runs
                .get(&index)
                .is_some_and(|run| run.serial == serial)
            {
                c.player.runs.remove(&index);
                c.repaint();
            }
        });
    if let Err(e) = spawned {
        lock(core).player.runs.remove(&index);
        log::error!("Запуск макроса: {e}");
    }
}

// Java stores letter key names as A..Z. The PTY needs the typed character.
pub(crate) fn terminal_key(mut combo: String) -> String {
    let key = combo.rsplit('+').next().unwrap_or("");
    if key == "INSERT" {
        combo.truncate(combo.len() - key.len());
        combo.push_str("INS");
    } else if key.len() == 1 && !combo.split('+').any(|m| m == "SHIFT") {
        let start = combo.len() - 1;
        combo[start..].make_ascii_lowercase();
    }
    combo
}

#[test]
fn a_tap_never_loops_by_itself_and_stops_what_runs() {
    let mut p = Player::default();
    // Два быстрых касания обычной кнопки — это два запуска, а не бесконечный цикл.
    assert_eq!(p.gesture(1, Trigger::Tap, Mode::Once), Some(Mode::Once));
    assert_eq!(p.gesture(1, Trigger::Tap, Mode::Once), Some(Mode::Once));
    assert_eq!(p.gesture(1, Trigger::Tap, Mode::Hold), Some(Mode::Once));
    assert_eq!(p.gesture(1, Trigger::Hold, Mode::Hold), Some(Mode::Hold));
    assert_eq!(p.gesture(1, Trigger::Once, Mode::Loop), Some(Mode::Once));
    assert_eq!(p.gesture(1, Trigger::Tap, Mode::Loop), Some(Mode::Loop));
    let (tx, rx) = mpsc::channel();
    p.runs.insert(2, Run { serial: 1, session: 2, mode: Mode::Loop, _cancel: tx });
    assert_eq!(p.gesture(2, Trigger::Tap, Mode::Loop), None);
    assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Disconnected)));
}
