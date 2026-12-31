//! Интерфейс целиком: документы, модели, события и обновление кадра.
use crate::anim::{Motion, MotionEvent};
use crate::bind::{has_calls, lookup, store, Func, On, Plan, World};
use crate::cascade::{Linked, Report, Rules};
use crate::css::{parse_selectors, parse_sheet, MediaList, Screen};
use crate::diag::{Diagnostic, Log, Pos, Severity};
use crate::dom::{Dirty, ElementId, Id, Kind};
use crate::expr::Value;
use crate::form::Control;
use crate::html::{expand_templates, parse, Tpl, TplElement};
use crate::input::{Focus, Pointer};
use crate::layout::{run, Input, Layout, R};
use crate::style::{Display, Prop, Set, Style};
use crate::text::{Shaper, TextEngine};
use crate::token::{dir_of, join_path, tokenize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DocId {
    pub(crate) index: u32,
    gen: u32,
}

/// Вызов из `data-on-*`, для которого приложение не зарегистрировало функцию.
#[derive(Clone, Debug, PartialEq)]
pub struct Action {
    pub name: Arc<str>,
    pub args: Vec<Value>,
    pub document: DocId,
    pub element: ElementId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EventKind {
    Click,
    Back,
    Focus,
    Blur,
    Input,
    Change,
    ContextMenu,
    TransitionEnd,
    AnimationStart,
    AnimationIteration,
    AnimationEnd,
}

/// Событие для слушателя.
#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    pub kind: EventKind,
    pub document: DocId,
    pub target: ElementId,
    /// Элемент слушателя.
    pub current: ElementId,
    pub listener: u32,
    /// Свойство перехода или имя анимации.
    pub name: Option<Arc<str>>,
    pub elapsed: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub nodes: usize,
    pub styled: usize,
    pub layouts: usize,
    /// Всего раскладок с запуска.
    pub laid: usize,
}

/// Слои отладочной разметки.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Overlay {
    pub outlines: bool,
    pub target: bool,
    pub focus: bool,
}

pub struct Doc {
    pub path: Arc<str>,
    pub root: Id,
    linked: Vec<Linked>,
    pub rules: Rules,
    pub layout: Layout,
    relayout: bool,
    /// Стили, сменившиеся без новой раскладки: старый и новый.
    swaps: Vec<(Arc<Style>, Arc<Style>)>,
    /// Файлы документа и время их изменения.
    files: BTreeMap<String, Option<std::time::SystemTime>>,
    rem: f32,
    calls: bool,
    report: Report,
}

pub(crate) struct Slot {
    gen: u32,
    pub(crate) doc: Option<Box<Doc>>,
}

pub type Loader = Box<dyn Fn(&str) -> std::io::Result<Vec<u8>> + Send>;

pub struct Ui {
    pub(crate) world: World,
    pub(crate) shaper: Shaper,
    pub(crate) screen: Screen,
    pub(crate) slots: Vec<Slot>,
    /// Снизу вверх.
    pub(crate) order: Vec<u32>,
    loader: Loader,
    pub(crate) images: HashMap<Arc<str>, Option<(f32, f32)>>,
    faces: HashSet<(Arc<str>, Arc<str>, (u16, u16), bool)>,
    pub(crate) pointers: Vec<Pointer>,
    pub(crate) pointer: usize,
    pub(crate) focus: Focus,
    /// Элементы под `:hover`, `:active` и `:focus`.
    pub(crate) stated: Vec<Id>,
    pub(crate) fling: Option<crate::input::Fling>,
    /// Время событий указателя.
    pub(crate) now: f64,
    /// Рисовать и то, что за краем экрана: тест сверяет так отсечение.
    #[doc(hidden)]
    pub paint_hidden: bool,
    models_dirty: bool,
    pub(crate) dirty: bool,
    moving: BTreeSet<Id>,
    listeners: Vec<Option<(ElementId, EventKind)>>,
    pub(crate) actions: Vec<Action>,
    pub(crate) events: Vec<Event>,
    pub(crate) sounds: Vec<Arc<str>>,
    watch: bool,
    watch_clock: f32,
    pub overlay: Overlay,
    stats: Stats,
    pub(crate) selection: Option<crate::input::PageSelection>,
    /// Семейство шрифта, если в стилях его нет.
    default_font: Option<Arc<str>>,
}

impl Ui {
    pub fn new(engine: Box<dyn TextEngine>) -> Ui {
        Ui {
            world: World::default(),
            shaper: Shaper::new(engine),
            screen: Screen { width: 800.0, height: 600.0, ratio: 1.0 },
            slots: vec![],
            order: vec![],
            loader: Box::new(|p| std::fs::read(p)),
            images: HashMap::new(),
            faces: HashSet::new(),
            pointers: vec![Pointer::default()],
            stated: vec![],
            pointer: 0,
            focus: Focus::default(),
            fling: None,
            now: 0.0,
            paint_hidden: false,
            models_dirty: false,
            dirty: true,
            moving: BTreeSet::new(),
            listeners: vec![],
            actions: vec![],
            events: vec![],
            sounds: vec![],
            watch: false,
            watch_clock: 0.0,
            overlay: Overlay::default(),
            stats: Stats::default(),
            selection: None,
            default_font: None,
        }
    }
    /// Откуда брать файлы: по умолчанию с диска.
    pub fn set_loader(&mut self, f: Loader) {
        self.loader = f;
    }
    /// Следить за файлами и перечитывать изменённые.
    pub fn set_hot_reload(&mut self, on: bool) {
        self.watch = on;
    }

    // ------------------------------------------------------------ документы

    pub(crate) fn slot(&self, index: u32) -> Option<&Doc> {
        self.slots.get(index as usize)?.doc.as_deref()
    }
    pub fn doc(&self, d: DocId) -> Option<&Doc> {
        self.slots.get(d.index as usize).filter(|s| s.gen == d.gen)?.doc.as_deref()
    }
    pub(crate) fn doc_id(&self, index: u32) -> DocId {
        DocId { index, gen: self.slots.get(index as usize).map_or(0, |s| s.gen) }
    }
    pub fn documents(&self) -> Vec<DocId> {
        self.order.iter().map(|i| self.doc_id(*i)).collect()
    }

    fn read_text(&mut self, path: &str) -> Result<String, String> {
        let bytes = (self.loader)(path).map_err(|e| e.to_string())?;
        String::from_utf8(bytes).map_err(|_| "the file is not valid UTF-8".into())
    }

    /// Читает документ и его стили. `None`, если в HTML есть ошибка.
    #[allow(clippy::type_complexity)]
    fn read(&mut self, path: &str) -> Option<(Arc<Plan>, Vec<Linked>, BTreeMap<String, Option<std::time::SystemTime>>)> {
        let file: Arc<str> = path.into();
        let mut files = BTreeMap::from([(path.to_string(), stamp(path))]);
        let text = match self.read_text(path) {
            Ok(t) => t,
            Err(m) => {
                self.world.log.push(Diagnostic { severity: Severity::Error, file, pos: Pos::default(), message: format!("cannot read the file: {m}") });
                return None;
            }
        };
        let mut out = Vec::new();
        let tree = parse(&text, &mut Log { file: file.clone(), out: &mut out });
        let mut tree = match tree {
            Some(t) => t,
            None => {
                self.world.log.extend(out);
                return None;
            }
        };
        let mut log = Log { file: file.clone(), out: &mut out };
        expand_templates(&mut tree, &mut log);
        let plan = Arc::new(Plan::new(&tree, false, &mut log));
        let mut links = Vec::new();
        find_links(&tree, &mut links);
        let mut linked = Vec::new();
        for (href, media, pos) in links {
            let css: Arc<str> = join_path(dir_of(path), &href).into();
            files.insert(css.to_string(), stamp(&css));
            let media = MediaList::parse(&media, &mut Log { file: file.clone(), out: &mut out });
            match self.read_text(&css) {
                Ok(text) => {
                    let sheet = parse_sheet(&text, dir_of(&css), &mut Log { file: css.clone(), out: &mut out });
                    linked.push(Linked { path: css, media, sheet: Arc::new(sheet) });
                }
                Err(m) => out.push(Diagnostic { severity: Severity::Error, file: file.clone(), pos, message: format!("cannot read the style sheet '{css}': {m}") }),
            }
        }
        self.world.log.extend(out);
        for l in &linked {
            for f in &l.sheet.faces {
                let key = (f.family.clone(), f.src.clone(), f.weight, f.italic);
                if self.faces.contains(&key) {
                    continue;
                }
                let added = (self.loader)(&f.src)
                    .map_err(|e| e.to_string())
                    .and_then(|data| self.shaper.engine.add_font(&f.family, f.weight, f.italic, Arc::new(data)));
                let ready = added.is_ok();
                if let Err(m) = added {
                    let message = format!("cannot load the font '{}': {m}", f.src);
                    self.world.log.push(Diagnostic { severity: Severity::Error, file: l.path.clone(), pos: Pos::default(), message });
                }
                // Шрифт, которого пока нет, ищется снова при перезагрузке страницы.
                if ready {
                    self.faces.insert(key);
                    self.shaper.reset();
                }
            }
        }
        Some((plan, linked, files))
    }

    pub fn load(&mut self, path: &str) -> Option<DocId> {
        let read = self.read(path)?;
        let index = match self.slots.iter().position(|s| s.doc.is_none()) {
            Some(i) => i,
            None => {
                self.slots.push(Slot { gen: 1, doc: None });
                self.slots.len() - 1
            }
        } as u32;
        self.install(index, path, read);
        self.order.push(index);
        self.update(0.0);
        Some(self.doc_id(index))
    }

    #[allow(clippy::type_complexity)]
    fn install(&mut self, index: u32, path: &str, read: (Arc<Plan>, Vec<Linked>, BTreeMap<String, Option<std::time::SystemTime>>)) {
        let (plan, linked, files) = read;
        self.world.files.insert(index, path.into());
        let calls = has_calls(&plan);
        let root = self.world.root(&plan, index);
        self.world.end_pass(index);
        let rules = Rules::new(&linked, &self.screen);
        let doc = Doc {
            path: path.into(),
            root,
            linked,
            rules,
            layout: Layout::default(),
            swaps: vec![],
            relayout: true,
            files,
            rem: 16.0,
            calls,
            report: Report::default(),
        };
        self.slots[index as usize].doc = Some(Box::new(doc));
        self.dirty = true;
    }

    pub fn unload(&mut self, d: DocId) -> bool {
        if self.doc(d).is_none() {
            return false;
        }
        self.clear(d.index);
        let s = &mut self.slots[d.index as usize];
        s.gen += 1;
        self.order.retain(|i| *i != d.index);
        true
    }
    fn clear(&mut self, index: u32) {
        if let Some(doc) = self.slots[index as usize].doc.take() {
            self.world.drop_node(doc.root);
            self.world.end_pass(index);
        }
        self.forget_gone();
        self.dirty = true;
    }

    /// Файл изменился: перечитывает документы, которые им пользуются.
    /// С ошибкой в новом файле старый экран остаётся.
    pub fn file_changed(&mut self, path: &str) {
        self.images.remove(path);
        for index in self.order.clone() {
            let Some(doc) = self.slot(index) else { continue };
            if !doc.files.contains_key(path) {
                continue;
            }
            let (main, root) = (doc.path.clone(), doc.root);
            // До чтения: правка посреди него не должна потеряться.
            let now = stamp(path);
            let Some(read) = self.read(&main) else {
                if let Some(d) = self.slots[index as usize].doc.as_mut() {
                    d.files.insert(path.into(), now);
                }
                continue;
            };
            // Состояние переживает перезагрузку по id элементов.
            let mut kept: HashMap<String, (Option<Control>, (f32, f32), bool)> = HashMap::new();
            let focus = self.focused();
            // Без id прокрутка находит своё место по пути от корня.
            let mut places: Vec<(Vec<(Arc<str>, usize)>, (f32, f32))> = Vec::new();
            self.world.dom.walk(root, &mut |id, e| {
                if e.id().is_none() && e.scroll != (0.0, 0.0) {
                    places.push((self.world.dom.path(root, id), e.scroll));
                }
                if let Some(name) = e.id() {
                    let dirty = matches!(
                        &e.control,
                        Some(Control::Check { dirty: true, .. } | Control::Range { dirty: true, .. })
                    ) || matches!(&e.control, Some(Control::Text(f)) if f.dirty);
                    kept.insert(name.into(), (e.control.clone().filter(|_| dirty), e.scroll, focus == Some(id)));
                }
            });
            let visible = self.focus.visible;
            self.clear(index);
            self.install(index, &main, read);
            let mut found = Vec::new();
            if let Some(d) = self.slot(index) {
                self.world.dom.walk(d.root, &mut |id, e| {
                    if let Some(k) = e.id().and_then(|n| kept.remove(n)) {
                        found.push((id, k));
                    }
                });
            }
            if let Some(root) = self.slot(index).map(|d| d.root) {
                for (path, scroll) in places {
                    if let Some(e) = self.world.dom.follow(root, &path).and_then(|i| self.world.dom.elem_mut(i)) {
                        e.scroll = scroll;
                    }
                }
            }
            let mut again = None;
            for (id, (control, scroll, focused)) in found {
                if let Some(e) = self.world.dom.elem_mut(id) {
                    e.scroll = scroll;
                    let same = |a: &Control, b: &Control| std::mem::discriminant(a) == std::mem::discriminant(b);
                    if let (Some(new), Some(old)) = (&mut e.control, control) {
                        if same(new, &old) {
                            *new = old;
                        }
                    }
                }
                if focused {
                    again = Some(id);
                }
            }
            self.update(0.0);
            if let Some(id) = again {
                self.put_focus(Some(id), visible);
            }
        }
    }

    fn poll_files(&mut self, dt: f32) {
        self.watch_clock += dt;
        if !self.watch || self.watch_clock < 0.25 {
            return;
        }
        self.check_files();
    }
    /// Забывает размеры картинок: их файлы могли появиться или измениться.
    pub fn forget_images(&mut self) {
        if !std::mem::take(&mut self.images).is_empty() {
            self.world.relayout = true;
        }
    }
    /// Перечитывает изменённые файлы сразу, не дожидаясь своей очереди.
    /// `true`, если что-то перечитано.
    pub fn check_files(&mut self) -> bool {
        self.watch_clock = 0.0;
        let mut changed = BTreeSet::new();
        for i in &self.order {
            for (p, t) in self.slot(*i).map(|d| &d.files).into_iter().flatten() {
                let now = stamp(p);
                if now.is_some() && now != *t {
                    changed.insert(p.clone());
                }
            }
        }
        for p in &changed {
            // Страница и её стили, изменённые вместе, читаются один раз.
            let fresh = |d: &Doc| d.files.get(p).is_some_and(|t| *t != stamp(p));
            if self.order.iter().any(|i| self.slot(*i).is_some_and(fresh)) {
                self.file_changed(p);
            }
        }
        !changed.is_empty()
    }

    // ------------------------------------------------------------ экран

    /// Размер в пикселях CSS и число точек экрана на пиксель.
    pub fn set_viewport(&mut self, width: f32, height: f32, ratio: f32) {
        let screen = Screen { width, height, ratio };
        if self.screen == screen {
            return;
        }
        self.screen = screen;
        for i in self.order.clone() {
            let Some(d) = self.slots[i as usize].doc.as_mut() else { continue };
            d.rules = Rules::new(&d.linked, &screen);
            d.relayout = true;
            let root = d.root;
            self.world.touch(root, Dirty::Deep);
            restyle_all(&mut self.world, root);
        }
        self.dirty = true;
    }
    pub fn viewport(&self) -> Screen {
        self.screen
    }
    pub fn set_default_font(&mut self, family: &str) {
        self.default_font = Some(family.into());
        for i in self.order.clone() {
            if let Some(root) = self.slot(i).map(|d| d.root) {
                restyle_all(&mut self.world, root);
            }
        }
        self.dirty = true;
    }

    // ------------------------------------------------------------ модели

    pub(crate) fn models_changed(&mut self) {
        self.models_dirty = true;
    }

    pub fn set(&mut self, model: &str, name: &str, value: impl Into<Value>) {
        let value = value.into();
        let m = match self.world.models.get_mut(model) {
            Some(m) => m,
            None => self.world.models.entry(model.into()).or_default(),
        };
        if lookup(m, name).as_ref() == Some(&value) {
            return;
        }
        if !store(m, name, value.clone()) {
            m.insert(name.into(), value);
        }
        self.models_dirty = true;
    }
    pub fn get(&self, model: &str, name: &str) -> Option<Value> {
        lookup(self.world.models.get(model)?, name)
    }
    /// Заменяет всю модель записью.
    pub fn set_model(&mut self, model: &str, value: Value) {
        if let Value::Map(m) = value {
            self.world.models.insert(model.into(), (*m).clone());
            self.models_dirty = true;
        }
    }
    pub fn remove_model(&mut self, model: &str) {
        self.models_dirty |= self.world.models.remove(model).is_some();
    }
    pub fn register(&mut self, name: &str, f: Func) {
        self.world.functions.insert(name.into(), f);
        self.models_dirty = true;
    }
    pub fn set_localize(&mut self, f: impl Fn(&str) -> Option<String> + Send + 'static) {
        self.world.localize = Some(Box::new(f));
        self.models_dirty = true;
    }
    pub fn clear_localize(&mut self) {
        self.models_dirty |= self.world.localize.take().is_some();
    }
    /// Перевод из файла `ключ=значение`; строки с `#` это примечания.
    pub fn load_language(&mut self, path: &str) -> bool {
        let Ok(text) = self.read_text(path) else { return false };
        let map: HashMap<String, String> = text
            .lines()
            .filter(|l| !l.trim_start().starts_with('#'))
            .filter_map(|l| l.split_once('='))
            .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
            .collect();
        self.set_localize(move |k| map.get(k).cloned());
        true
    }

    // ------------------------------------------------------------ очереди

    pub fn take_actions(&mut self) -> Vec<Action> {
        std::mem::take(&mut self.actions)
    }
    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }
    /// Имена звуков из `data-sound-*`.
    pub fn take_sounds(&mut self) -> Vec<Arc<str>> {
        std::mem::take(&mut self.sounds)
    }
    pub fn take_diagnostics(&mut self) -> Vec<Diagnostic> {
        std::mem::take(&mut self.world.log)
    }
    /// События элемента и всего, что внутри него.
    pub fn listen(&mut self, element: ElementId, kind: EventKind) -> Option<u32> {
        self.world.dom.resolve(element)?;
        self.listeners.push(Some((element, kind)));
        Some(self.listeners.len() as u32 - 1)
    }
    pub fn unlisten(&mut self, listener: u32) {
        if let Some(l) = self.listeners.get_mut(listener as usize) {
            *l = None;
        }
    }

    /// Событие элемента: сначала слушатели, потом ближайший `data-on-*`.
    pub(crate) fn emit(&mut self, kind: EventKind, id: Id, name: Option<Arc<str>>, elapsed: f32) {
        let Some(target) = self.world.dom.elem(id).map(|_| self.world.dom.handle(id)) else { return };
        let index = self.world.dom.node(id).doc;
        let document = self.doc_id(index);
        let chain: Vec<Id> = self.world.dom.chain(id).collect();
        for up in &chain {
            let current = self.world.dom.handle(*up);
            for (i, l) in self.listeners.iter().enumerate() {
                if *l == Some((current, kind)) {
                    self.events.push(Event { kind, document, target, current, listener: i as u32, name: name.clone(), elapsed });
                }
            }
        }
        let on = match kind {
            EventKind::Click => On::Click,
            EventKind::Back => On::Back,
            EventKind::Input => On::Input,
            EventKind::Change => On::Change,
            EventKind::ContextMenu => On::ContextMenu,
            EventKind::AnimationEnd => On::AnimationEnd,
            _ => return,
        };
        self.handle(on, &chain);
    }

    /// Зовёт ближайший обработчик на цепочке предков.
    pub(crate) fn handle(&mut self, on: On, chain: &[Id]) -> bool {
        for up in chain {
            let Some(e) = self.world.dom.elem(*up) else { continue };
            let binds = e.binds.clone();
            let scope = e.scope;
            let Some(h) = binds.on.iter().find(|h| h.on == on) else { continue };
            let index = self.world.dom.node(*up).doc;
            // С неизвестным значением функция не вызывается: о нём уже сказано.
            let args = h.args.iter().map(|a| self.world.try_eval(a, scope, index, h.pos)).collect::<Option<Vec<Value>>>();
            let Some(args) = args else { return true };
            if let Some(f) = self.world.functions.get_mut(&h.name) {
                f(&crate::bind::Call { name: &h.name, args: &args });
                self.models_dirty = true;
            } else {
                let (document, element) = (self.doc_id(index), self.world.dom.handle(*up));
                self.actions.push(Action { name: h.name.clone(), args, document, element });
            }
            return true;
        }
        false
    }

    // ------------------------------------------------------------ элементы

    pub fn find(&self, d: DocId, id: &str) -> Option<ElementId> {
        let mut out = None;
        self.world.dom.walk(self.doc(d)?.root, &mut |i, e| {
            if out.is_none() && e.id() == Some(id) {
                out = Some(i);
            }
        });
        out.map(|i| self.world.dom.handle(i))
    }
    pub fn query_all(&self, d: DocId, selector: &str) -> Result<Vec<ElementId>, String> {
        let list = parse_selectors(&tokenize(selector), None)?;
        let mut out = Vec::new();
        if let Some(doc) = self.doc(d) {
            self.world.dom.walk(doc.root, &mut |i, _| {
                if list.iter().any(|s| s.pseudo.is_none() && self.world.dom.matches(i, s)) {
                    out.push(self.world.dom.handle(i));
                }
            });
        }
        Ok(out)
    }
    pub fn query(&self, d: DocId, selector: &str) -> Option<ElementId> {
        self.query_all(d, selector).ok()?.first().copied()
    }
    pub fn parent(&self, e: ElementId) -> Option<ElementId> {
        let p = self.world.dom.parent_elem(self.world.dom.resolve(e)?)?;
        Some(self.world.dom.handle(p))
    }
    pub fn attribute(&self, e: ElementId, name: &str) -> Option<&str> {
        self.world.dom.elem(self.world.dom.resolve(e)?)?.attr(name)
    }
    pub fn tag(&self, e: ElementId) -> Option<&str> {
        Some(&self.world.dom.elem(self.world.dom.resolve(e)?)?.tag)
    }
    pub fn text(&self, e: ElementId) -> Option<String> {
        let id = self.world.dom.resolve(e)?;
        let mut s = String::new();
        self.world.dom.text(id, &mut s);
        Some(s)
    }
    /// Стиль, который видно сейчас, с переходами и анимациями.
    pub fn style(&self, e: ElementId) -> Option<Arc<Style>> {
        Some(self.world.dom.elem(self.world.dom.resolve(e)?)?.style.clone())
    }
    /// Значение свойства текстом, как `getComputedStyle`: у видимого элемента
    /// размеры и отступы в пикселях. `None` для чужого или сборного свойства.
    pub fn computed(&self, e: ElementId, name: &str) -> Option<String> {
        use crate::style::Prop;
        let id = self.world.dom.resolve(e)?;
        let style = self.world.dom.elem(id)?.style.clone();
        if name.starts_with("--") {
            return Some(style.vars.get(name).map_or(String::new(), |v| crate::show::tokens(v)));
        }
        let p = Prop::find(name)?;
        let layout = &self.slot(self.world.dom.node(id).doc)?.layout;
        if let Some(b) = layout.box_of(id) {
            let (l, r) = (&layout.boxes[b].layout, layout.border_box(b));
            let inner = if style.box_sizing == crate::style::BoxSizing::BorderBox { r } else { layout.content_box(b) };
            let used = match p {
                Prop::Width => Some(inner.w),
                Prop::Height => Some(inner.h),
                Prop::MarginTop => Some(l.margin.top),
                Prop::MarginRight => Some(l.margin.right),
                Prop::MarginBottom => Some(l.margin.bottom),
                Prop::MarginLeft => Some(l.margin.left),
                Prop::PaddingTop => Some(l.padding.top),
                Prop::PaddingRight => Some(l.padding.right),
                Prop::PaddingBottom => Some(l.padding.bottom),
                Prop::PaddingLeft => Some(l.padding.left),
                _ => None,
            };
            if let Some(v) = used {
                return Some(crate::show::number(v) + "px");
            }
        }
        if matches!(p, Prop::MinWidth | Prop::MinHeight) && style.get(p) == crate::style::Style::initial().get(p) {
            let flex = |d| matches!(crate::cascade::blockify(d), crate::style::Display::Flex | crate::style::Display::Grid);
            let item = self.world.dom.parent_elem(id).and_then(|i| self.world.dom.elem(i)).is_some_and(|e| flex(e.style.display));
            return Some(if item { "auto" } else { "0px" }.into());
        }
        Some(style.css(p))
    }
    /// Рамка элемента; `None`, если его не видно.
    pub fn rect(&self, e: ElementId) -> Option<R> {
        let id = self.world.dom.resolve(e)?;
        self.rect_of(id)
    }
    pub(crate) fn rect_of(&self, id: Id) -> Option<R> {
        self.slot(self.world.dom.node(id).doc)?.layout.rect(id)
    }
    /// Куски всего текста документа по строкам.
    pub fn all_text_rects(&self, d: DocId) -> Vec<R> {
        let Some(doc) = self.doc(d) else { return vec![] };
        let mut out: Vec<R> = doc.layout.texts.keys().flat_map(|t| doc.layout.text_rects(*t)).collect();
        for (b, x) in doc.layout.boxes.iter().enumerate().filter(|b| matches!(b.1.kind, crate::layout::BoxKind::Control(..))) {
            if matches!(self.world.dom.elem(x.node).and_then(|e| e.control.as_ref()), Some(Control::Text(_))) {
                out.push(doc.layout.content_box(b));
            }
        }
        out
    }
    /// Размер содержимого области прокрутки.
    pub fn scroll_size(&self, e: ElementId) -> Option<(f32, f32)> {
        let id = self.world.dom.resolve(e)?;
        let l = &self.slot(self.world.dom.node(id).doc)?.layout;
        Some(l.scroll_size(l.box_of(id)?))
    }
    pub fn text_rects(&self, e: ElementId) -> Vec<Vec<R>> {
        let Some(id) = self.world.dom.resolve(e) else { return vec![] };
        let Some(doc) = self.slot(self.world.dom.node(id).doc) else { return vec![] };
        let kids = self.world.dom.node(id).children.iter();
        kids.filter(|c| matches!(self.world.dom.node(**c).kind, Kind::Text(_))).map(|c| doc.layout.text_rects(*c)).collect()
    }
    fn own(&mut self, id: Id, name: &str) {
        if let Some(e) = self.world.dom.elem_mut(id) {
            if !e.host.iter().any(|h| &**h == name) {
                e.host.push(name.into());
            }
        }
    }
    /// Меняет атрибут; привязка этого атрибута больше не действует.
    pub fn set_attribute(&mut self, e: ElementId, name: &str, value: Option<&str>) -> bool {
        let name = name.to_ascii_lowercase();
        let binding = name.starts_with("data-on-") || name.starts_with("data-class-");
        let fixed = matches!(name.as_str(), "data-model" | "data-if" | "data-for" | "data-value" | "data-l10n");
        let Some(id) = self.world.dom.resolve(e).filter(|_| !binding && !fixed) else { return false };
        self.own(id, &name);
        self.dirty |= self.world.set_attr(id, &name, value.map(Into::into));
        true
    }
    pub fn add_class(&mut self, e: ElementId, class: &str) -> bool {
        self.change_class(e, class, true)
    }
    pub fn remove_class(&mut self, e: ElementId, class: &str) -> bool {
        self.change_class(e, class, false)
    }
    fn change_class(&mut self, e: ElementId, class: &str, on: bool) -> bool {
        let Some(id) = self.world.dom.resolve(e) else { return false };
        let now = self.world.dom.elem(id).and_then(|e| e.attr("class")).unwrap_or("").to_string();
        let mut list: Vec<&str> = now.split_ascii_whitespace().filter(|c| *c != class).collect();
        if on {
            list.push(class);
        }
        self.own(id, "class");
        self.dirty |= self.world.set_attr(id, "class", Some(list.join(" ").into()));
        true
    }
    pub fn set_text(&mut self, e: ElementId, text: &str) -> bool {
        let Some(id) = self.world.dom.resolve(e) else { return false };
        self.world.set_text(id, text);
        self.forget_gone();
        self.dirty = true;
        true
    }
    /// Значение элемента формы.
    pub fn value(&self, e: ElementId) -> Option<Value> {
        Some(match self.world.dom.elem(self.world.dom.resolve(e)?)?.control.as_ref()? {
            Control::Check { on, .. } => (*on).into(),
            Control::Range { value, .. } => (*value).into(),
            Control::Text(f) => f.text.as_str().into(),
            Control::Hidden => return None,
        })
    }
    pub fn set_value(&mut self, e: ElementId, v: impl Into<Value>) -> bool {
        let Some(id) = self.world.dom.resolve(e) else { return false };
        self.world.set_control(id, &v.into());
        self.dirty = true;
        true
    }
    pub fn scroll(&self, e: ElementId) -> Option<(f32, f32)> {
        Some(self.world.dom.elem(self.world.dom.resolve(e)?)?.scroll)
    }
    pub fn set_scroll(&mut self, e: ElementId, x: f32, y: f32) -> bool {
        let Some(id) = self.world.dom.resolve(e) else { return false };
        // Место задано явно, инерция его не сдвигает.
        self.fling = None;
        self.scroll_to(id, x, y);
        true
    }
    pub(crate) fn scroll_to(&mut self, id: Id, x: f32, y: f32) {
        if let Some(e) = self.world.dom.elem_mut(id) {
            e.scroll = (x, y);
        }
        let index = self.world.dom.node(id).doc;
        self.locate(index);
        self.dirty = true;
    }
    fn locate(&mut self, index: u32) {
        if let Some(d) = self.slots.get_mut(index as usize).and_then(|s| s.doc.as_mut()) {
            d.layout.locate(&mut self.world.dom, self.screen.ratio);
        }
    }

    pub(crate) fn forget_gone(&mut self) {
        let gone = std::mem::take(&mut self.world.gone);
        if gone.is_empty() {
            return;
        }
        for id in &gone {
            self.moving.remove(id);
        }
        let dom = &self.world.dom;
        for l in &mut self.listeners {
            if l.is_some_and(|l| dom.resolve(l.0).is_none()) {
                *l = None;
            }
        }
        if self.selection.as_ref().is_some_and(|s| gone.contains(&s.root)) {
            self.selection = None;
        }
    }

    // ------------------------------------------------------------ кадр

    pub fn stats(&self) -> Stats {
        self.stats
    }
    /// Нужны ли ещё кадры без новых событий.
    pub fn animating(&self) -> bool {
        self.dirty || self.models_dirty || self.input_running() || self.moving.iter().any(|i| motions(&self.world, *i).any(Motion::running))
    }

    /// Кадры нужны только бесконечным анимациям: их можно рисовать реже.
    pub fn only_endless(&self) -> bool {
        !self.dirty && !self.models_dirty && !self.input_running() && self.moving.iter().all(|i| motions(&self.world, *i).all(Motion::endless))
    }

    /// Двигает время и пересчитывает то, что изменилось. `true`, если
    /// картинка стала другой.
    pub fn update(&mut self, dt: f32) -> bool {
        let dt = if dt.is_finite() { dt.max(0.0) } else { 0.0 };
        self.poll_files(dt);
        self.stats = Stats { nodes: self.world.dom.len(), laid: self.stats.laid, ..Stats::default() };
        let mut fired = Vec::new();
        let scrolled = self.advance_input(dt);
        let mut moved = false;
        if dt > 0.0 {
            for id in &self.moving {
                let Some(e) = self.world.dom.elem_mut(*id) else { continue };
                let [before, after] = &mut e.pseudo;
                let all = e.motion.as_deref_mut().into_iter().chain(before.iter_mut().chain(after).map(|p| &mut p.1));
                for m in all {
                    moved |= m.running();
                    let mut list = Vec::new();
                    m.advance(dt as f64, &mut list);
                    fired.extend(list.into_iter().map(|f| (*id, f)));
                }
            }
        }
        let dirty = std::mem::take(&mut self.models_dirty);
        for i in self.order.clone() {
            let Some(d) = self.slot(i) else { continue };
            if dirty || d.calls {
                self.world.refresh(d.root);
                self.world.end_pass(i);
            }
        }
        self.forget_gone();
        let relayout = std::mem::take(&mut self.world.relayout);
        let mut changed = std::mem::take(&mut self.dirty) | scrolled | moved | relayout;
        let mut placed = false;
        for i in self.order.clone() {
            let Some(mut d) = self.slots[i as usize].doc.take() else { continue };
            d.relayout |= relayout;
            let stale = self.world.dom.elem(d.root).is_some_and(|e| e.dirty != Dirty::Clean);
            if stale {
                let mut pass = Restyle {
                    world: &mut self.world,
                    doc: &mut d,
                    screen: &self.screen,
                    moving: &mut self.moving,
                    font: self.default_font.as_ref(),
                    styled: 0,
                };
                let root = pass.doc.root;
                pass.doc.report.share(true);
                pass.run(root, None, Dirty::Clean, true);
                pass.doc.report.share(false);
                self.stats.styled += pass.styled;
                for (pos, message) in std::mem::take(&mut d.report.new) {
                    self.world.log.push(Diagnostic { severity: Severity::Warning, file: d.path.clone(), pos, message });
                }
                changed = true;
            }
            if stale || moved {
                show(&mut self.world, &mut d, &self.screen, None, &[]);
            }
            let swaps = std::mem::take(&mut d.swaps);
            if !d.relayout && !swaps.is_empty() {
                d.layout.restyle(&swaps);
                changed = true;
            }
            if d.relayout {
                d.relayout = false;
                self.load_images(&d);
                let images = &self.images;
                let dir = dir_of(&d.path).to_string();
                let size = |src: &str| images.get(&*join_path(&dir, src)).copied().flatten();
                let input = Input { dom: &self.world.dom, root: d.root, width: self.screen.width, height: self.screen.height, image_size: &size };
                d.layout = run(&input, &mut self.shaper);
                d.layout.locate(&mut self.world.dom, self.screen.ratio);
                d.layout.measure_ink();
                self.stats.layouts += 1;
                self.stats.laid += 1;
                (placed, changed) = (true, true);
            }
            self.slots[i as usize].doc = Some(d);
        }
        self.moving.retain(|i| motions(&self.world, *i).next().is_some());
        for (id, (kind, name, elapsed)) in fired {
            let kind = match kind {
                MotionEvent::TransitionEnd => EventKind::TransitionEnd,
                MotionEvent::AnimationStart => EventKind::AnimationStart,
                MotionEvent::AnimationIteration => EventKind::AnimationIteration,
                MotionEvent::AnimationEnd => EventKind::AnimationEnd,
            };
            self.emit(kind, id, Some(name), elapsed);
        }
        self.settle_input(placed);
        changed
    }

    fn load_images(&mut self, d: &Doc) {
        let dir = dir_of(&d.path);
        let mut list: Vec<Arc<str>> = Vec::new();
        self.world.dom.walk(d.root, &mut |_, e| {
            if &*e.tag == "img" {
                list.extend(e.attr("src").map(|s| join_path(dir, s).into()));
            }
        });
        for path in list {
            self.image(&path);
        }
    }
    /// Размер картинки в пикселях.
    pub fn image(&mut self, path: &str) -> Option<(f32, f32)> {
        if let Some(i) = self.images.get(path) {
            return *i;
        }
        let real = (self.loader)(path).ok().and_then(|b| image_size(&b));
        let size = real.filter(|s| s.0.max(s.1) <= MAX_IMAGE);
        if size.is_none() {
            let message = match real {
                Some((w, h)) => format!("cannot read the image: {w} x {h} is larger than {MAX_IMAGE} x {MAX_IMAGE}"),
                None => "cannot read the image: expected a PNG file".into(),
            };
            self.world.log.push(Diagnostic { severity: Severity::Warning, file: path.into(), pos: Pos::default(), message });
        }
        self.images.insert(path.into(), size);
        size
    }
}

#[cfg(feature = "raster")]
impl Ui {
    /// Снимок экрана на белом фоне, как в браузере.
    pub fn snapshot(&mut self, raster: &mut crate::raster::Raster) -> Option<crate::raster::Pixmap> {
        let (w, h, k) = (self.screen.width, self.screen.height, self.screen.ratio);
        let mut pix = crate::raster::Pixmap::new((w * k).round() as u32, (h * k).round() as u32)?;
        pix.data_mut().fill(255);
        let items = self.paint();
        let base = crate::value::Affine([k, 0.0, 0.0, k, 0.0, 0.0]);
        let (engine, loader) = (&mut self.shaper.engine, &self.loader);
        raster.draw(&mut pix, &items, base, &mut |f, s, g| engine.outline(f, s, g), &mut |p| loader(p).ok());
        Some(pix)
    }
    /// Кадр для видеокарты: прямоугольники и плитки, снизу вверх.
    pub fn compose<T: Clone>(&mut self, tiles: &mut crate::tiles::Tiles<T>, make: &mut dyn FnMut(crate::raster::Pixmap) -> T) -> Vec<crate::tiles::Op<T>> {
        let items = self.paint();
        let screen = R { x: 0.0, y: 0.0, w: self.screen.width, h: self.screen.height };
        let (engine, loader) = (&mut self.shaper.engine, &self.loader);
        tiles.compose(&items, screen, self.screen.ratio, &mut |f, s, g| engine.outline(f, s, g), &mut |p| loader(p).ok(), make)
    }
}

fn stamp(path: &str) -> Option<std::time::SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// Размер из заголовка PNG.
/// Больше этого видеокарта не примет, а память кончится.
pub(crate) const MAX_IMAGE: f32 = 8192.0;

pub(crate) fn image_size(b: &[u8]) -> Option<(f32, f32)> {
    if b.len() < 24 || !b.starts_with(b"\x89PNG\r\n\x1a\n") {
        return None;
    }
    let n = |i: usize| u32::from_be_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]) as f32;
    Some((n(16), n(20)))
}

fn find_links(t: &TplElement, out: &mut Vec<(String, String, Pos)>) {
    if t.tag == "link" && t.attr("rel").is_some_and(|r| r.split_ascii_whitespace().any(|w| w.eq_ignore_ascii_case("stylesheet"))) {
        if let Some(h) = t.attr("href") {
            out.push((h.into(), t.attr("media").unwrap_or("").into(), t.pos));
        }
    }
    for c in &t.children {
        if let Tpl::Element(e) = c {
            find_links(e, out);
        }
    }
}

fn motions(world: &World, id: Id) -> impl Iterator<Item = &Motion> {
    let e = world.dom.elem(id);
    let own = e.and_then(|e| e.motion.as_deref()).into_iter();
    own.chain(e.into_iter().flat_map(|e| e.pseudo.iter().flatten().map(|p| &p.1))).filter(|m| !m.is_empty())
}

fn restyle_all(world: &mut World, id: Id) {
    if let Some(e) = world.dom.elem_mut(id) {
        e.dirty = Dirty::Deep;
        for c in world.dom.node(id).children.clone() {
            restyle_all(world, c);
        }
    }
}

// ---------------------------------------------------------------- стили

struct Restyle<'a> {
    world: &'a mut World,
    doc: &'a mut Doc,
    screen: &'a Screen,
    moving: &'a mut BTreeSet<Id>,
    font: Option<&'a Arc<str>>,
    styled: usize,
}

impl Restyle<'_> {
    /// Каскад для помеченных элементов. `shown`: предки не скрыты.
    /// `force`: `Own` пересчитывает сам элемент, `Deep` ещё и всех потомков.
    fn run(&mut self, id: Id, parent: Option<&Arc<Style>>, force: Dirty, shown: bool) {
        let Some(e) = self.world.dom.elem(id) else { return };
        let dirty = e.dirty.max(force);
        if dirty == Dirty::Clean {
            return;
        }
        let mut down = false;
        let mut visible = shown && e.base.as_ref().is_some_and(|b| b.display != Display::None);
        if dirty >= Dirty::Own {
            self.styled += 1;
            let mut c = self.doc.rules.compute(&self.world.dom, id, parent.map(|p| &**p), self.screen, self.doc.rem, None, &mut self.doc.report);
            if parent.is_none() {
                if let (Some(f), true) = (self.font, c.style.font_family.is_empty()) {
                    Arc::make_mut(&mut c.style).font_family = Arc::new(vec![f.clone()]);
                }
                let rem = c.style.fs();
                down |= rem != self.doc.rem;
                self.doc.rem = rem;
            }
            visible = shown && c.style.display != Display::None;
            let size = self.doc.layout.rect(id).map_or((0.0, 0.0), |r| (r.w, r.h));
            let had_box = self.doc.layout.rect(id).is_some();
            let style = c.style;
            let Some(e) = self.world.dom.elem_mut(id) else { return };
            let same = e.base.as_ref().is_some_and(|b| Arc::ptr_eq(b, &style) || *b == style);
            down |= !same;
            let mut look = Look { rules: &self.doc.rules, screen: self.screen, rem: self.doc.rem, size };
            let old = e.base.take();
            let shown_now = e.style.clone();
            let base = if same { old.clone().unwrap_or(style) } else { style };
            look.settle(&mut e.motion, old.as_ref(), &shown_now, &base, parent, visible && had_box, visible);
            for (i, new) in [c.before, c.after].into_iter().enumerate() {
                let slot = if i == 0 { &mut e.before } else { &mut e.after };
                match new {
                    None => {
                        if slot.take().is_some() {
                            self.doc.relayout = true;
                        }
                        e.pseudo[i] = None;
                    }
                    Some(s) => {
                        let s = Arc::new(s);
                        let was = e.pseudo[i].take();
                        let mut motion = None;
                        let mut old = None;
                        if let Some(w) = was {
                            old = Some(w.0);
                            motion = Some(Box::new(w.1));
                        } else {
                            self.doc.relayout = true;
                        }
                        let seen = slot.clone().unwrap_or_else(|| s.clone());
                        look.settle(&mut motion, old.as_ref(), &seen, &s, Some(&base), visible && had_box, visible);
                        slot.get_or_insert_with(|| s.clone());
                        e.pseudo[i] = Some(Box::new((s, motion.map(|m| *m).unwrap_or_default())));
                    }
                }
            }
            e.placeholder = c.placeholder.map(Arc::new);
            e.base = Some(base);
            if motions(self.world, id).next().is_some() {
                self.moving.insert(id);
            }
        }
        let Some(e) = self.world.dom.elem_mut(id) else { return };
        e.dirty = Dirty::Clean;
        let base = e.base.clone();
        let kids = &self.world.dom.node(id).children;
        // Соседей пересчитывают вместе, если правила смотрят на соседей.
        let deep = dirty == Dirty::Deep || self.doc.rules.reach.siblings && kids.iter().any(|c| self.world.dom.elem(*c).is_some_and(|e| e.dirty >= Dirty::Own));
        let force = match (deep, down) {
            (true, _) => Dirty::Deep,
            (_, true) => Dirty::Own,
            _ => Dirty::Clean,
        };
        for i in 0..self.world.dom.node(id).children.len() {
            let c = self.world.dom.node(id).children[i];
            self.run(c, base.as_ref(), force, visible);
        }
    }
}

struct Look<'a> {
    rules: &'a Rules,
    screen: &'a Screen,
    rem: f32,
    size: (f32, f32),
}

impl Look<'_> {
    #[allow(clippy::too_many_arguments)]
    fn settle(
        &mut self, motion: &mut Option<Box<Motion>>, old: Option<&Arc<Style>>, shown: &Arc<Style>, new: &Arc<Style>, parent: Option<&Arc<Style>>,
        rendered: bool, visible: bool,
    ) {
        if motion.is_none() && new.animation_name.is_empty() && old.is_none_or(|o| Arc::ptr_eq(o, new)) {
            return;
        }
        let mut m = motion.take().unwrap_or_default();
        if let Some(old) = old {
            m.restyle(old, shown, new, rendered, self.size);
        }
        m.sync(new, parent.map(|p| &**p), self.rules, self.screen, self.rem, visible);
        if !m.is_empty() {
            *motion = Some(m);
        }
    }
}

/// Годится ли прежняя раскладка новому стилю.
fn fits(new: &Style, old: &Style) -> bool {
    // transform и filter держат абсолютные элементы, а безымянные обёртки
    // хранят свою копию наследуемых значений.
    new.same_layout(old)
        && new.transform.is_empty() == old.transform.is_empty()
        && (new.filter == crate::value::Filter::NONE) == (old.filter == crate::value::Filter::NONE)
        && new.visibility == old.visibility
        && new.pointer_events == old.pointer_events
        && new.user_select == old.user_select
}

/// Видимые стили: каскад, унаследованные от предков движения и свои.
fn show(world: &mut World, doc: &mut Doc, screen: &Screen, at: Option<(Id, &Arc<Style>)>, from: &[Set]) {
    let id = at.map_or(doc.root, |a| a.0);
    let size = doc.layout.rect(id).map_or((0.0, 0.0), |r| (r.w, r.h));
    let Some(e) = world.dom.elem_mut(id) else { return };
    let Some(base) = e.base.clone() else { return };
    let (mut style, down) = mixed(&base, at.map(|a| a.1), from, e.motion.as_deref(), size);
    // Длины в `em` идут за шрифтом, который двигает переход.
    if style.font_size != base.font_size {
        let own = e.motion.as_deref().map_or(vec![], |m| m.values(&base, size));
        let font = Some(style.fs());
        let mut style_now = doc.rules.compute(&world.dom, id, at.map(|a| &**a.1), screen, doc.rem, font, &mut doc.report).style;
        let fresh = Arc::make_mut(&mut style_now);
        if fresh.font_family.is_empty() {
            fresh.font_family = base.font_family.clone();
        }
        down.iter().chain(&own).for_each(|s| fresh.set(s.clone()));
        style = style_now;
    }
    let Some(e) = world.dom.elem_mut(id) else { return };
    if !e.source.as_ref().is_some_and(|s| Arc::ptr_eq(&style, s)) {
        if e.source.is_none() {
            // Начальный стиль один на всех, коробок с ним нет.
            doc.relayout |= *style != *e.style && !fits(&style, &e.style);
            e.style = Arc::new((*style).clone());
        } else if *style != *e.style {
            doc.relayout |= !fits(&style, &e.style);
            // Стиль каскада у соседей общий, а раскладка ищет коробки по
            // адресу стиля: у каждого элемента он свой.
            let own = Arc::new((*style).clone());
            doc.swaps.push((std::mem::replace(&mut e.style, own.clone()), own));
        }
        e.source = Some(style);
    }
    for (i, slot) in [&mut e.before, &mut e.after].into_iter().enumerate() {
        let (Some(p), Some(old)) = (&e.pseudo[i], slot) else { continue };
        let (style, _) = mixed(&p.0, Some(&base), &down, Some(&p.1), size);
        if *style != **old {
            doc.relayout |= !fits(&style, old);
            doc.swaps.push((std::mem::replace(old, style.clone()), style));
        }
    }
    for i in 0..world.dom.node(id).children.len() {
        let c = world.dom.node(id).children[i];
        if world.dom.elem(c).is_some() {
            show(world, doc, screen, Some((c, &base)), &down);
        }
    }
}

/// Стиль кадра и значения, которые он передаёт детям.
fn mixed(base: &Arc<Style>, parent: Option<&Arc<Style>>, from: &[Set], motion: Option<&Motion>, size: (f32, f32)) -> (Arc<Style>, Vec<Set>) {
    // Одинаковое с родителем значение считается унаследованным.
    let mut sets: Vec<Set> = from.iter().filter(|s| parent.is_some_and(|p| base.same(p, s.prop()))).cloned().collect();
    for s in motion.map_or(vec![], |m| m.values(base, size)) {
        sets.retain(|o| o.prop() != s.prop());
        sets.push(s);
    }
    if sets.is_empty() {
        return (base.clone(), sets);
    }
    let mut style = (**base).clone();
    for s in &sets {
        style.set(s.clone());
    }
    sets.retain(|s| s.prop().inherited() || s.prop() == Prop::Color);
    (Arc::new(style), sets)
}

impl Doc {
    pub fn root(&self) -> Id {
        self.root
    }
}

pub(crate) fn is_page(tag: &str) -> bool {
    matches!(tag, "html" | "body")
}
