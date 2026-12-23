//! A run owns its original PTY id. Dropping the sender interrupts delays as well as loops.
use crate::{
    encode_key_combo, lock,
    macros::{Book, MacroStep},
    KeyOutput, Shared,
};
use std::{
    collections::HashMap,
    sync::{
        mpsc::{self, RecvTimeoutError},
        Arc,
    },
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger {
    Tap,
    Hold,
    Release,
    Once,
}

#[derive(Default)]
pub struct Player {
    runs: HashMap<usize, Run>,
    last: Option<(usize, u64, Instant)>,
    serial: u64,
}
struct Run {
    serial: u64,
    session: u64,
    mode: Mode,
    _cancel: mpsc::Sender<()>,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Once,
    Hold,
    Loop,
}

impl Player {
    pub fn is_playing(&self) -> bool {
        !self.runs.is_empty()
    }
    pub fn active(&self, index: usize) -> bool {
        self.runs.contains_key(&index)
    }
    pub fn stop(&mut self) {
        self.runs.clear();
        self.last = None;
    }
    pub fn stop_repeats(&mut self) {
        self.runs.retain(|_, r| r.mode == Mode::Once);
        self.last = None;
    }
    pub fn closed(&mut self, id: u64) {
        self.runs.retain(|_, r| r.session != id);
    }
    fn gesture(&mut self, i: usize, sid: u64, trigger: Trigger, now: Instant) -> Option<Mode> {
        if trigger == Trigger::Release {
            if self.runs.get(&i).is_some_and(|r| r.mode == Mode::Hold) {
                self.runs.remove(&i);
            }
            return None;
        }
        let last = self.last.take();
        if let Some(run) = self.runs.remove(&i) {
            if run.mode != Mode::Once {
                return None;
            }
        }
        Some(match trigger {
            Trigger::Tap
                if last.is_some_and(|(j, s, t)| {
                    i == j && sid == s && now.duration_since(t) <= Duration::from_millis(320)
                }) =>
            {
                Mode::Loop
            }
            Trigger::Tap => {
                self.last = Some((i, sid, now));
                Mode::Once
            }
            Trigger::Hold => Mode::Hold,
            Trigger::Once => Mode::Once,
            Trigger::Release => unreachable!(),
        })
    }
}

pub fn start(core: &Shared, index: usize, trigger: Trigger, preview: Option<Arc<Book>>) {
    let mut c = lock(core);
    let book = preview.unwrap_or_else(|| c.macros().clone());
    let sid = c.sessions.active().filter(|s| s.running).map(|s| s.id);
    let p = &mut c.player;
    let Some(mode) = p.gesture(index, sid.unwrap_or_default(), trigger, Instant::now()) else {
        c.repaint();
        return;
    };
    let Some(sid) = sid else { return };
    if book.validate(index).is_err() {
        return;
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
                        MacroStep::DelayMs(_) => unreachable!(),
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
fn double_tap_only_loops_same_button_in_same_session() {
    let mut p = Player::default();
    let now = Instant::now();
    let mut tap = |i, s, t| {
        p.gesture(i, s, Trigger::Tap, now + Duration::from_millis(t))
            .unwrap()
    };
    assert_eq!(tap(1, 1, 0), Mode::Once);
    assert_eq!(tap(1, 2, 10), Mode::Once);
    assert_eq!(tap(2, 2, 20), Mode::Once);
    assert_eq!(tap(2, 2, 350), Mode::Once);
    assert_eq!(tap(2, 2, 500), Mode::Loop);
    let (tx, rx) = mpsc::channel();
    p.runs.insert(
        2,
        Run {
            serial: 1,
            session: 2,
            mode: Mode::Loop,
            _cancel: tx,
        },
    );
    assert_eq!(
        p.gesture(2, 2, Trigger::Tap, now + Duration::from_secs(1)),
        None
    );
    assert!(matches!(
        rx.try_recv(),
        Err(mpsc::TryRecvError::Disconnected)
    ));
}
