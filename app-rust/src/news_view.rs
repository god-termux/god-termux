//! Страница обновления на HTML: `news/page.html` и `news/style.css`. Что в сборке нового и кто это делал,
//! берётся из `update`. Она же листом снизу предлагает обновиться при запуске.
use crate::{
    i18n::{english, tr},
    rakit_view::{self, Slot, View},
    translate,
    update::{self, Commit, Kind, Log, News, Release, Step},
};
use gpui::*;
use rakit::{
    expr::Value,
    fonts::FileFonts,
    ui::{DocId, Ui},
};
use std::{cell::RefCell, collections::BTreeMap, rc::Rc, sync::Arc};

const HTML: &str = include_str!("news/page.html");
const CSS: &str = include_str!("news/style.css");
/// Цвета кружков авторов, белые буквы читаются на каждом.
const FACES: [&str; 6] = ["#2f6bff", "#c2571a", "#8a3fd1", "#14795a", "#b8326b", "#4c5fa8"];

/// Что просит страница.
#[derive(Clone, Copy, PartialEq)]
pub enum Act {
    Back,
    Check,
    Load,
    Stop,
    Install,
    /// Скачать, если надо, и поставить без вопроса Android.
    Dsu,
    Auto,
    Skip,
    Update,
}
pub type Sink = Rc<dyn Fn(Act, &mut Window, &mut App)>;

/// Из чего собрана страница. Пока это не меняется, модель не трогаем.
#[derive(Clone, PartialEq)]
struct Seen {
    dsu: bool,
    step: Step,
    news: Option<News>,
    history: Arc<Log>,
    open: Option<u64>,
    sheet: bool,
    dark: bool,
    auto: bool,
    english: bool,
    /// На какой язык переведены описания и коммиты. Подписи страницы остаются на языке приложения.
    lang: Option<&'static str>,
    picking: bool,
    /// Версия переводов, идёт ли работа, ошибка.
    words: (u64, bool, String),
}

pub(crate) struct State {
    pub view: View,
    doc: Option<DocId>,
    seen: Option<Seen>,
    /// Раскрытая прошлая сборка.
    open: Option<u64>,
    lang: Option<&'static str>,
    /// Показан выбор языка.
    picking: bool,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

pub(crate) fn with<T>(f: impl FnOnce(&mut State) -> T) -> Option<T> {
    STATE.with(|s| s.borrow_mut().as_mut().map(f))
}

type Map = BTreeMap<String, Value>;

fn map<const N: usize>(pairs: [(&str, Value); N]) -> Value {
    Value::Map(Arc::new(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect()))
}
fn list(items: impl Iterator<Item = Value>) -> Value {
    Value::List(Arc::new(items.collect()))
}

/// `2026-12-27` словами.
fn date(raw: &str) -> String {
    const RU: [&str; 12] = ["января", "февраля", "марта", "апреля", "мая", "июня", "июля", "августа", "сентября", "октября", "ноября", "декабря"];
    const EN: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    let part = |i: usize| raw.split('-').nth(i).and_then(|p| p.parse::<usize>().ok());
    match (part(0), part(1), part(2)) {
        (Some(year), Some(month @ 1..=12), Some(day)) if english() => format!("{} {day}, {year}", EN[month - 1]),
        (Some(year), Some(month @ 1..=12), Some(day)) => format!("{day} {} {year}", RU[month - 1]),
        _ => raw.to_string(),
    }
}

/// «1 коммит», «2 коммита», «5 коммитов».
fn commits_word(n: usize) -> String {
    if english() {
        return format!("{n} {}", if n == 1 { "commit" } else { "commits" });
    }
    let word = match (n % 10, n % 100) {
        (1, r) if r != 11 => "коммит",
        (2..=4, r) if !(12..=14).contains(&r) => "коммита",
        _ => "коммитов",
    };
    format!("{n} {word}")
}

/// Одна или две буквы для кружка: `CrafterMinecrafter` — CM, `Claude Opus 5.6` — CO.
fn letters(name: &str) -> String {
    let words: Vec<char> = name.split_whitespace().filter_map(|w| w.chars().next()).filter(|c| c.is_alphabetic()).collect();
    let capitals = || name.chars().filter(|c| c.is_uppercase()).collect::<Vec<_>>();
    let picked = if words.len() > 1 { words } else { capitals() };
    let short: String = picked.into_iter().take(2).collect();
    if short.is_empty() { name.chars().take(1).flat_map(char::to_uppercase).collect() } else { short }
}

fn face(name: &str) -> &'static str {
    let sum = name.bytes().fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(b.into()));
    FACES[sum as usize % FACES.len()]
}

/// Начало строки, целыми словами.
fn brief(text: &str) -> String {
    const MOST: usize = 46;
    if text.chars().count() <= MOST {
        return text.to_string();
    }
    // На знак больше: слово, кончившееся ровно на границе, остаётся.
    let head: String = text.chars().take(MOST + 1).collect();
    let cut = head.rfind(' ').unwrap_or(head.len());
    format!("{}…", head[..cut].trim_end_matches([' ', ',', ':', '.']))
}

/// Строка на выбранном языке, а пока перевода нет, как есть.
fn say(text: &str, lang: Option<&str>) -> String {
    lang.and_then(|l| translate::get(l, text)).unwrap_or_else(|| text.to_string())
}

/// Описание есть по-русски и по-английски, на остальные языки переводится английское.
fn lines<'a>(release: &'a Release, lang: Option<&str>) -> Vec<(Kind, &'a str)> {
    release.notes(lang.map_or_else(english, |l| l != "ru"))
}

fn notes(release: &Release, lang: Option<&str>) -> Value {
    // Пока перевода нет, строка остаётся на языке приложения.
    let plain = lines(release, None);
    list(lines(release, lang).into_iter().enumerate().map(|(i, (kind, text))| {
        let ready = lang.and_then(|l| translate::get(l, text));
        let text = ready.unwrap_or_else(|| plain.get(i).map_or(text, |p| p.1).to_string());
        let (kind, tag) = match kind {
            Kind::New => ("new", tr("Новое", "New")),
            Kind::Fix => ("fix", tr("Исправлено", "Fixed")),
            Kind::Other => ("else", tr("Прочее", "Other")),
        };
        map([("kind", kind.into()), ("tag", tag.into()), ("text", text.into())])
    }))
}

fn commits(all: &[Commit], lang: Option<&str>) -> Value {
    list(all.iter().take(60).map(|c| {
        let meta = format!("· {}", c.by.join(", "));
        map([("id", c.id.as_str().into()), ("title", say(&c.title, lang).into()), ("meta", meta.into())])
    }))
}

fn people(all: &[Commit], log: &Log) -> Value {
    let mut count: Vec<(&str, usize)> = vec![];
    for name in all.iter().flat_map(|c| &c.by) {
        match count.iter_mut().find(|p| p.0 == name) {
            Some(p) => p.1 += 1,
            None => count.push((name, 1)),
        }
    }
    count.sort_by_key(|p| std::cmp::Reverse(p.1));
    list(count.into_iter().take(12).map(|(name, n)| {
        let login = log.people.get(name).map_or("", |p| &*p.login);
        let photo = if log.face(login).is_some() { format!("face/{login}.png") } else { String::new() };
        map([("name", name.into()), ("login", login.into()), ("photo", photo.into()), ("letters", letters(name).into()), ("color", face(name).into()), ("count", commits_word(n).into())])
    }))
}

fn model(seen: &Seen) -> Map {
    let (mine, version) = update::installed();
    let words = seen.lang;
    let has_news = seen.news.is_some();
    let shown = match &seen.news {
        Some(news) => Some(news.release()),
        None => seen.history.builds.iter().find(|r| r.build == mine).cloned(),
    };
    let build = shown.as_ref().map_or(mine, |r| r.build);
    let size = seen.news.as_ref().map_or(0, News::size).max(1);
    let mib = |bytes: u64| bytes.div_ceil(1 << 20);
    let bytes = if let Step::Loading(bytes) = seen.step { bytes } else { 0 };
    let loading = matches!(seen.step, Step::Loading(_));
    let ready = has_news && seen.step == Step::Ready;
    let installing = seen.step == Step::Installing;
    let busy = loading || installing || seen.step == Step::Checking;
    let kicker = match (&seen.step, has_news) {
        (Step::Checking, _) => tr("Проверяю GitHub…", "Checking GitHub…"),
        (Step::Ready, true) => tr("Скачано и проверено", "Downloaded and verified"),
        (Step::Installing, _) => tr("Устанавливаю…", "Installing…"),
        (Step::Loading(_), true) => tr("Скачиваю", "Downloading"),
        (_, true) => tr("Вышло обновление", "An update is out"),
        (Step::Latest, _) => tr("Новее ничего нет", "Nothing newer"),
        _ => tr("Установлена", "Installed"),
    };
    let title = if build == 0 { "God Terminal".to_string() } else { trf!("Сборка {}", "Build {}", build) };
    let commit_list = shown.as_ref().map_or(&[][..], |r| &r.commits);
    let old = seen.history.builds.iter().filter(|r| r.build != build).take(20);
    let history = list(old.map(|r| {
        let open = seen.open == Some(r.build);
        let first = lines(r, None).first().map(|n| n.1.to_string()).unwrap_or_default();
        let name = brief(&first);
        map([
            ("build", (r.build as f64).into()),
            ("name", name.into()),
            ("meta", format!("{} · {}", date(&r.date), commits_word(r.commits.len())).into()),
            ("open", open.into()),
        ])
    }));
    let open = seen.open.and_then(|b| seen.history.builds.iter().find(|r| r.build == b));
    let texts = map([
        ("back", tr("‹ Назад", "‹ Back").into()),
        ("load", trf!("Скачать, {} МБ", "Download, {} MB", mib(size)).into()),
        ("install", tr("Установить", "Install").into()),
        ("dsu", tr("Поставить через dsu", "Install through dsu").into()),
        ("dsu_hint", tr("Без вопросов Android, через беспроводную отладку. God Terminal закроется и откроется сам", "No questions from Android, through wireless debugging. God Terminal closes and opens again by itself").into()),
        ("installing", tr("Сейчас God Terminal закроется и откроется уже новым", "God Terminal is about to close and open again, already updated").into()),
        ("stop", tr("Остановить", "Stop").into()),
        ("check", tr("Проверить сейчас", "Check now").into()),
        ("notes", if has_news { tr("Что нового", "What’s new") } else { tr("Что в этой сборке", "What’s in this build") }.into()),
        ("translate", if words.is_some() { tr("Оригинал", "Original") } else { tr("Перевести", "Translate") }.into()),
        ("translate_hint", tr("Переводит MyMemory: описание сборки уйдёт на их сервер", "Translated by MyMemory: the build notes go to their server").into()),
        ("translating", tr("Перевожу…", "Translating…").into()),
        ("people", tr("Кто это сделал", "Who made it").into()),
        ("history", tr("Прошлые сборки", "Earlier builds").into()),
        ("auto", tr("Проверять при запуске", "Check at launch").into()),
        ("auto_hint", tr("Меньше 1 КБ. Сама сборка скачивается только по кнопке", "Under 1 KB. The build itself is downloaded only when you tap").into()),
        ("foot", if ready {
            tr("Открытые сеансы при установке закроются", "Open sessions will close during the installation").into()
        } else {
            trf!("Сборки с GitHub, ветка {}", "Builds from GitHub, branch {}", update::BRANCH).into()
        }),
        ("skip", tr("Пропустить", "Skip").into()),
        ("later", tr("Позже", "Later").into()),
        ("update", tr("Обновить", "Update").into()),
    ]);
    let note_list = shown.as_ref().map_or_else(|| list([].into_iter()), |r| notes(r, words));
    let error = if let Step::Failed(e) = &seen.step { e.clone() } else { String::new() };
    [
        ("t", texts),
        ("sheet", seen.sheet.into()),
        ("dark", seen.dark.into()),
        ("auto", seen.auto.into()),
        ("has_news", has_news.into()),
        ("kicker", kicker.into()),
        ("title", title.into()),
        ("build", (build as f64).into()),
        ("mine", (mine as f64).into()),
        ("version", if version.is_empty() { String::new() } else { trf!("версия {version}", "version {version}") }.into()),
        ("date", shown.as_ref().map(|r| date(&r.date)).unwrap_or_default().into()),
        ("size", trf!("{} МБ", "{} MB", mib(size)).into()),
        ("error", error.into()),
        ("loading", loading.into()),
        ("picking", seen.picking.into()),
        ("translating", (words.is_some() && seen.words.1).into()),
        ("trouble", if words.is_some() { seen.words.2.clone() } else { String::new() }.into()),
        ("langs", list(translate::LANGS.iter().map(|(code, name)| {
            map([("code", (*code).into()), ("name", (*name).into()), ("on", (words == Some(*code)).into())])
        }))),
        ("percent", ((bytes * 100 / size).min(100) as f64).into()),
        ("progress", trf!("Скачано {} из {} МБ", "{} of {} MB downloaded", bytes >> 20, mib(size)).into()),
        ("ready", ready.into()),
        ("installing", installing.into()),
        ("can_dsu", (has_news && !busy && seen.dsu).into()),
        ("can_load", (has_news && !busy && !ready).into()),
        ("can_check", (!has_news && !busy).into()),
        ("has_notes", note_list_filled(&note_list).into()),
        ("notes", note_list),
        ("has_people", (!commit_list.is_empty()).into()),
        ("people", people(commit_list, &seen.history)),
        ("commits", commits(commit_list, words)),
        // Лист при запуске показывает только новую сборку.
        ("has_history", (!seen.sheet && note_list_filled(&history)).into()),
        ("history", history),
        // Раскрыта бывает одна сборка, её списки лежат отдельно: внутри списка другой список не привязать.
        ("open_notes", open.map_or_else(|| list([].into_iter()), |r| notes(r, words))),
        ("open_commits", commits(open.map_or(&[], |r| &r.commits), words)),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect()
}

fn note_list_filled(v: &Value) -> bool {
    matches!(v, Value::List(items) if !items.is_empty())
}

impl State {
    fn new() -> State {
        let mut ui = Ui::new(Box::new(FileFonts::new().with_system()));
        ui.set_loader(Box::new(|path| {
            if let Some((_, face)) = path.split_once("face/") {
                return update::history().face(face.trim_end_matches(".png")).ok_or_else(|| std::io::ErrorKind::NotFound.into());
            }
            Ok(if path.ends_with(".css") { CSS } else { HTML }.into())
        }));
        ui.set_default_font("sans-serif");
        State { view: View::new(ui), doc: None, seen: None, open: None, lang: None, picking: false }
    }

    fn frame(&mut self, size: Size<Pixels>, k: f32, sheet: Option<&News>, dark: bool, auto: bool) -> Vec<Act> {
        let resized = self.view.resize(size, k);
        let state = update::state();
        let news = sheet.cloned().or(state.news);
        let step = if sheet.is_some() { Step::Found } else { state.step };
        let mut seen = Seen { dsu: update::has_dsu(), step, news, history: update::history(), open: self.open, sheet: sheet.is_some(), dark, auto, english: english(), lang: self.lang, picking: self.picking, words: translate::state() };
        self.show(&seen);
        if self.doc.is_none() {
            self.doc = self.view.ui.load("news/page.html");
        }
        self.view.long_press();
        let mut changed = self.view.advance() | resized;
        let mut acts = vec![];
        for a in self.view.ui.take_actions() {
            let arg = a.args.first().map(|v| v.to_string()).unwrap_or_default();
            acts.push(match &*a.name {
                "back" => Act::Back,
                "check" => Act::Check,
                "load" => Act::Load,
                "stop" => Act::Stop,
                "install" => Act::Install,
                "dsu" => Act::Dsu,
                "auto" => Act::Auto,
                "skip" => Act::Skip,
                "update" => Act::Update,
                "toggle" => {
                    self.open = arg.parse().ok().filter(|b| self.open != Some(*b));
                    continue;
                }
                "translate" => {
                    // Перевод убирается тем же нажатием.
                    self.picking = self.lang.take().is_none() && !self.picking;
                    continue;
                }
                "speak" => {
                    self.lang = translate::LANGS.iter().map(|l| l.0).find(|l| *l == arg);
                    self.picking = false;
                    translate::retry();
                    continue;
                }
                "person" => {
                    if let Some(url) = update::person_url(&arg) {
                        crate::android::open_url(&url);
                    }
                    continue;
                }
                "commit" => {
                    if let Some(url) = update::commit_url(&arg) {
                        crate::android::open_url(&url);
                    }
                    continue;
                }
                other => {
                    log::warn!("обновление: неизвестная функция {other}()");
                    continue;
                }
            });
        }
        if (seen.open, seen.lang, seen.picking) != (self.open, self.lang, self.picking) {
            (seen.open, seen.lang, seen.picking) = (self.open, self.lang, self.picking);
            self.show(&seen);
            // Нажатие меняет вид сразу, в этом же кадре.
            self.view.ui.update(0.0);
            changed = true;
        }
        self.view.ui.take_events();
        self.view.ui.take_sounds();
        for d in self.view.ui.take_diagnostics() {
            log::warn!("обновление: {d}");
            #[cfg(test)]
            panic!("страница обновления: {d}");
        }
        self.view.compose(changed);
        acts
    }

    /// Следующая строка для переводчика, из видимых на странице.
    fn untranslated(&self) -> Option<(&'static str, String)> {
        let (lang, seen) = (self.lang?, self.seen.as_ref()?);
        let shown = match &seen.news {
            Some(news) => Some(news.release()),
            None => seen.history.builds.iter().find(|r| r.build == update::installed().0).cloned(),
        };
        let open = seen.open.and_then(|b| seen.history.builds.iter().find(|r| r.build == b));
        let all: Vec<&Release> = shown.iter().chain(open).collect();
        let texts = all.iter().flat_map(|r| lines(r, Some(lang)).into_iter().map(|n| n.1).chain(r.commits.iter().take(60).map(|c| &*c.title)));
        translate::take(lang, texts).map(|text| (lang, text))
    }

    fn show(&mut self, seen: &Seen) {
        if self.seen.as_ref() != Some(seen) {
            self.view.ui.set_model("up", Value::Map(Arc::new(model(seen))));
            self.seen = Some(seen.clone());
        }
    }
}

/// Страница закрыта: плитки и документ больше не нужны.
pub fn free(window: &mut Window, cx: &mut App) {
    if with(|_| ()).is_some() {
        rakit_view::free(Slot::News, window, cx);
        STATE.with(|s| *s.borrow_mut() = None);
    }
}

/// `sheet` — предложение обновиться поверх терминала, без него страница настроек.
pub fn render(sheet: Option<&News>, dark: bool, auto: bool, on: Sink) -> AnyElement {
    STATE.with(|s| {
        s.borrow_mut().get_or_insert_with(State::new);
    });
    let sheet = sheet.cloned();
    let surface = rakit_view::surface(Slot::News, Rc::new(|_, _, _| {}), move |size, k, window, cx| {
        let acts = with(|s| s.frame(size, k, sheet.as_ref(), dark, auto)).unwrap_or_default();
        if let Some((lang, text)) = with(|s| s.untranslated()).flatten() {
            if cfg!(test) {
                translate::work(lang, &text);
                return true;
            }
            // Строка переведена — кадр, в нём берётся следующая.
            let work = cx.background_executor().spawn(async move { translate::work(lang, &text) });
            window
                .spawn(cx, async move |cx| {
                    work.await;
                    let _ = cx.update(|window, _| window.refresh());
                })
                .detach();
        }
        // Второе нажатие в том же кадре пришлось бы уже на другую страницу.
        if let Some(act) = acts.first().copied() {
            #[cfg(test)]
            ASKED.with(|a| a.borrow_mut().push((act, on.clone())));
            window.defer(cx, move |window, cx| {
                if !cfg!(test) {
                    on(act, window, cx)
                }
            });
        }
        false
    });
    surface.size_full().into_any_element()
}

/// Проверка идёт одним куском, отложенное GPUI в ней не выполняет.
#[cfg(test)]
thread_local! {
    pub static ASKED: RefCell<Vec<(Act, Sink)>> = const { RefCell::new(vec![]) };
}
/// Документ и его место в окне для проверок.
#[cfg(test)]
pub fn probe<T>(f: impl FnOnce(&mut Ui, DocId, Point<Pixels>) -> T) -> Option<T> {
    with(|s| s.doc.map(|d| f(&mut s.view.ui, d, s.view.at))).flatten()
}

#[cfg(test)]
mod tests {
    use super::{brief, commits_word, date, letters};

    #[test]
    fn words_and_letters() {
        for (name, short) in [("CrafterMinecrafter", "CM"), ("Claude Opus 5.6", "CO"), ("mao", "M"), ("иван", "И"), ("agnostic-apollo", "A")] {
            assert_eq!(letters(name), short);
        }
        assert_eq!(brief("Обновления прямо из настроек"), "Обновления прямо из настроек");
        assert_eq!(brief("Chromium запускается на старых версиях Android и ядра"), "Chromium запускается на старых версиях Android…");
        let words: Vec<_> = [1, 2, 5, 11, 12, 21, 104].map(commits_word).into();
        assert_eq!(words, ["1 коммит", "2 коммита", "5 коммитов", "11 коммитов", "12 коммитов", "21 коммит", "104 коммита"]);
        assert_eq!((date("2026-12-27"), date("скоро")), ("27 декабря 2026".into(), "скоро".into()));
    }
}
