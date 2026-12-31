//! Полоска виджетов над терминалом и раскрытая карточка. Данные готовит `widgets`.
use crate::{
    i18n::tr,
    pages::{PageCmd, PageSink},
    rakit_view::{self, Slot, View},
    widgets::{self, DATA},
};
use gpui::*;
use rakit::{
    fonts::FileFonts,
    ui::{DocId, Ui},
};
use std::{cell::RefCell, rc::Rc};

/// Где полоска начинается и где под ней терминал. `top` — высота строки состояния и выреза.
pub fn place(top: Pixels) -> (Pixels, Pixels) {
    let d = crate::java::lock(&DATA);
    let height = px(d.height.max(16.0));
    if d.screen.camera.is_some() { (px(0.), height.max(top)) } else { (top, top + height) }
}

pub(crate) struct State {
    pub view: View,
    doc: Option<DocId>,
    epoch: Option<u64>,
    version: Option<u64>,
    dark: Option<bool>,
    open: Option<String>,
    /// Модели, которые сейчас есть в документе.
    models: Vec<String>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

pub(crate) fn with<T>(f: impl FnOnce(&mut State) -> T) -> Option<T> {
    STATE.with(|s| s.borrow_mut().as_mut().map(f))
}

enum Act {
    /// Команда в новой вкладке.
    Run(String),
}

fn file(name: &str) -> String {
    widgets::designs().join(name).to_string_lossy().into_owned()
}
/// Этих двух файлов на диске нет: разметку собирает `widgets`, стиль вшит.
const PAGE: &str = ".page.html";

fn load(path: &str) -> std::io::Result<Vec<u8>> {
    if path.ends_with(PAGE) {
        return Ok(crate::java::lock(&DATA).html.clone().into());
    }
    if path == file("default.css") {
        return Ok(widgets::STYLE.into());
    }
    if path == file("camera.css") {
        return Ok(crate::java::lock(&DATA).screen.css().into());
    }
    match std::fs::read(path) {
        // Свой вид бывает и без стиля.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && (path.ends_with("/style.css") || path == file("panel.css")) => Ok(vec![]),
        read => read,
    }
}

impl State {
    fn new() -> State {
        let mut ui = Ui::new(Box::new(FileFonts::new().with_system()));
        ui.set_loader(Box::new(load));
        ui.set_default_font("sans-serif");
        ui.set("app", "opened", false);
        State { view: View::new(ui), doc: None, epoch: None, version: None, dark: None, open: None, models: vec![] }
    }

    fn set_open(&mut self, name: Option<String>) {
        if self.open == name {
            return;
        }
        for (name, on) in [(&self.open, false), (&name, true)] {
            if let Some(name) = name {
                self.view.ui.set(&format!("w-{name}"), "open", on);
            }
        }
        self.view.ui.set("app", "opened", name.is_some());
        self.open = name.clone();
        widgets::set_open(name);
    }

    /// Берёт свежие значения. Блокировку снимка не держит дольше копирования.
    fn take_data(&mut self) {
        let (items, epoch, ask) = {
            let mut d = crate::java::lock(&DATA);
            let ask = d.ask.take();
            if self.version == Some(d.version) && self.epoch == Some(d.epoch) && ask.is_none() {
                return;
            }
            self.version = Some(d.version);
            (d.items.clone(), d.epoch, ask)
        };
        if self.open.as_ref().is_some_and(|o| items.iter().all(|(n, _)| n != o)) {
            self.set_open(None);
        }
        let ui = &mut self.view.ui;
        for old in std::mem::take(&mut self.models) {
            if items.iter().all(|(n, _)| *n != old) {
                ui.remove_model(&format!("w-{old}"));
            }
        }
        for (name, mut values) in items {
            values.insert("open".into(), (self.open.as_ref() == Some(&name)).into());
            ui.set_model(&format!("w-{name}"), rakit::expr::Value::Map(values.into()));
            self.models.push(name);
        }
        match ask {
            Some(Some(name)) if self.models.contains(&name) => self.set_open(Some(name)),
            Some(_) => self.set_open(None),
            None => {}
        }
        if self.epoch.replace(epoch) != Some(epoch) {
            let path = file(PAGE);
            self.view.ui.forget_images();
            match self.doc {
                Some(_) => self.view.ui.file_changed(&path),
                None => self.doc = self.view.ui.load(&path),
            }
            self.view.redraw();
        }
    }

    fn frame(&mut self, size: Size<Pixels>, k: f32, dark: bool) -> Vec<Act> {
        let resized = self.view.resize(size, k);
        if self.dark.replace(dark) != Some(dark) {
            self.view.ui.set("app", "dark", dark);
        }
        self.take_data();
        self.view.long_press();
        let mut changed = self.view.advance() | resized;
        let mut acts = Vec::new();
        for a in self.view.ui.take_actions() {
            let arg = a.args.first().map(|v| v.to_string()).unwrap_or_default();
            match &*a.name {
                "chip" => {
                    let model = format!("w-{arg}");
                    let get = |key: &str| self.view.ui.get(&model, key).filter(|v| v.truthy()).map(|v| v.to_string());
                    // Команда выполняется сразу, если раскрывать нечего.
                    match get("tap").filter(|_| ["body", "has_rows", "has_buttons", "has_history"].iter().all(|k| get(k).is_none())) {
                        Some(tap) => acts.push(Act::Run(tap)),
                        None => self.set_open(Some(arg).filter(|n| self.open.as_ref() != Some(n))),
                    }
                }
                "open" if self.models.contains(&arg) => self.set_open(Some(arg)),
                "shut" => self.set_open(None),
                "run" => acts.push(Act::Run(arg)),
                "sh" => widgets::run_hidden(arg),
                "copy" => {
                    crate::android::set_clipboard(&arg);
                    crate::jni_bridge::toast(tr("Скопировано", "Copied"));
                }
                "toast" => crate::jni_bridge::toast(&arg),
                other => log::warn!("виджеты: неизвестная функция {other}()"),
            }
            changed = true;
        }
        if !acts.is_empty() {
            self.set_open(None);
        }
        if changed {
            // Нажатие меняет вид сразу, в этом же кадре.
            self.view.ui.update(0.0);
        }
        self.view.ui.take_events();
        self.view.ui.take_sounds();
        for d in self.view.ui.take_diagnostics() {
            log::warn!("виджеты: {d}");
        }
        self.view.compose(changed);
        acts
    }
}

pub fn is_open() -> bool {
    with(|s| s.open.is_some()).unwrap_or(false)
}
/// `false`, если закрывать нечего.
pub fn close() -> bool {
    with(|s| s.open.is_some() && { s.set_open(None); true }).unwrap_or(false)
}

/// Полоски на экране нет: плитки не нужны, а без мода не нужен и документ.
pub fn hide(window: &mut Window, cx: &mut App) {
    close();
    rakit_view::free(Slot::Widgets, window, cx);
    if !widgets::enabled() {
        STATE.with(|s| *s.borrow_mut() = None);
    }
}

pub fn render(core: &crate::Shared, dark: bool, edges: Edges<Pixels>, on: PageSink) -> AnyElement {
    widgets::shown(core);
    STATE.with(|s| {
        s.borrow_mut().get_or_insert_with(State::new);
    });
    let asked = matches!(crate::java::lock(&DATA).ask, Some(Some(_)));
    let open = is_open() || asked;
    let surface = rakit_view::surface(Slot::Widgets, Rc::new(|_, _, _| {}), move |size, k, window, cx| {
        let was = is_open();
        let acts = with(|s| s.frame(size, k, dark)).unwrap_or_default();
        if !acts.is_empty() {
            window.defer(cx, move |window, cx| {
                for Act::Run(command) in acts {
                    on(PageCmd::RunCommand(command), window, cx);
                }
            });
        }
        // Место под карточку даёт следующий кадр.
        was != is_open() || is_open() != open
    });
    let (top, end) = place(edges.top);
    let wide = crate::java::lock(&DATA).screen.sides != [0.0; 2];
    let (left, right) = if wide { Default::default() } else { (edges.left, edges.right) };
    let place = div().absolute().left(left).right(right).top(top).occlude();
    let place = if open { place.bottom(edges.bottom) } else { place.h(end - top) };
    place.child(surface.size_full()).into_any_element()
}

/// Документ и его место в окне для проверок.
#[cfg(test)]
pub fn probe<T>(f: impl FnOnce(&mut Ui, DocId, Point<Pixels>) -> T) -> T {
    with(|s| f(&mut s.view.ui, s.doc.expect("полоска загружена"), s.view.at)).expect("полоска открыта")
}
