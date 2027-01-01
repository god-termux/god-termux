//! Обновление приложения с GitHub.
//!
//! В ветке лежит `app-rust/update.json`: номер последней сборки, что в ней нового, ссылка на APK в релизах и его сумма.
//! Приложение читает его при каждом запуске, а сам APK скачивает только по кнопке. Подпись сверяет Android при установке:
//! чужой файл поверх приложения не встанет.
use crate::{
    i18n::{english, tr},
    lock,
    paths::paths,
    web::{fetch, Part, Sink},
    Shared,
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, MutexGuard, OnceLock,
    },
};

pub const BRANCH: &str = "main";
const LIST: &str = "https://raw.githubusercontent.com/god-termux/god-termux/main/app-rust/update.json";
/// Что вошло в каждую сборку и кто это сделал. Качается один раз на сборку.
const LOG: &str = "https://raw.githubusercontent.com/god-termux/god-termux/main/app-rust/changelog.json";
const LOG_LIMIT: u64 = 1024 * 1024;
const GITHUB: &str = "https://github.com/";
const COMMITS: &str = "https://github.com/god-termux/god-termux/commit/";
/// Отсюда и только отсюда берётся APK.
const FILES: &str = "https://github.com/god-termux/god-termux/releases/download/";
const LIST_LIMIT: u64 = 64 * 1024;
const APK_LIMIT: u64 = 512 * 1024 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct News {
    pub build: u64,
    #[serde(default)]
    pub date: String,
    #[serde(default)]
    ru: String,
    #[serde(default)]
    en: String,
    /// APK по процессорам: `aarch64`, `arm`.
    #[serde(default)]
    apk: HashMap<String, Apk>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
struct Apk {
    url: String,
    size: u64,
    sha256: String,
}

/// Сборка в списке изменений, его пишет `changelog.py`.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Release {
    pub build: u64,
    #[serde(default)]
    pub date: String,
    #[serde(default)]
    ru: String,
    #[serde(default)]
    en: String,
    #[serde(default)]
    pub commits: Vec<Commit>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Commit {
    pub id: String,
    #[serde(default)]
    pub date: String,
    pub title: String,
    /// Автор, за ним соавторы.
    #[serde(default)]
    pub by: Vec<String>,
}

/// Автор на GitHub.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Person {
    pub login: String,
    /// Аватарка: PNG в base64.
    #[serde(default)]
    face: String,
}

/// Весь `changelog.json`.
#[derive(Debug, Default, PartialEq, Deserialize)]
pub struct Log {
    pub builds: Vec<Release>,
    /// По имени из коммита.
    #[serde(default)]
    pub people: std::collections::BTreeMap<String, Person>,
}

impl Log {
    /// Картинка для страницы, по логину.
    pub fn face(&self, login: &str) -> Option<Vec<u8>> {
        let person = self.people.values().find(|p| p.login == login)?;
        crate::session::decode_base64(person.face.as_bytes()).filter(|raw| raw.starts_with(b"\x89PNG"))
    }
}

/// О чём строка описания.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    New,
    Fix,
    Other,
}

impl Release {
    pub fn notes(&self, english: bool) -> Vec<(Kind, &str)> {
        let text = if english { &self.en } else { &self.ru };
        let lines = text.lines().map(str::trim).filter(|l| !l.is_empty()).take(40);
        lines
            .map(|line| match line.chars().next() {
                Some('+') => (Kind::New, line[1..].trim()),
                Some('!') => (Kind::Fix, line[1..].trim()),
                _ => (Kind::Other, line.trim_start_matches('•').trim()),
            })
            .collect()
    }
}

/// Адрес коммита на GitHub.
pub fn commit_url(id: &str) -> Option<String> {
    ((7..=40).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_hexdigit())).then(|| format!("{COMMITS}{id}"))
}

/// Страница автора на GitHub.
pub fn person_url(login: &str) -> Option<String> {
    ((1..=39).contains(&login.len()) && login.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')).then(|| format!("{GITHUB}{login}"))
}

static HISTORY: Mutex<Option<Arc<Log>>> = Mutex::new(None);

fn read_log(raw: &[u8]) -> Log {
    serde_json::from_slice(raw).unwrap_or_default()
}

/// Сборки от новых к старым: вшитый список и скачанный поверх него.
fn join(own: Log, fresh: Log) -> Log {
    let Log { builds: mut all, mut people } = fresh;
    for release in own.builds {
        if all.iter().all(|r| r.build != release.build) {
            all.push(release);
        }
    }
    all.sort_by_key(|r| std::cmp::Reverse(r.build));
    all.truncate(40);
    for (name, person) in own.people {
        people.entry(name).or_insert(person);
    }
    Log { builds: all, people }
}

fn log_file() -> PathBuf {
    folder().join("changelog.json")
}

pub fn history() -> Arc<Log> {
    let mut own = HISTORY.lock().unwrap_or_else(|e| e.into_inner());
    own.get_or_insert_with(|| {
        let saved = if cfg!(test) { vec![] } else { fs::read(log_file()).unwrap_or_default() };
        Arc::new(join(read_log(include_bytes!("../changelog.json")), read_log(&saved)))
    })
    .clone()
}

/// Узнаёт подробности о сборке. Без них обновление работает по-прежнему.
fn learn(build: u64) {
    if history().builds.iter().any(|r| r.build == build) {
        return;
    }
    let Ok(raw) = download_text(LOG, LOG_LIMIT) else { return };
    let fresh = read_log(&raw);
    if fresh.builds.is_empty() {
        return;
    }
    let all = join(read_log(include_bytes!("../changelog.json")), fresh);
    *HISTORY.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(all));
    if fs::create_dir_all(folder()).and_then(|()| fs::write(log_file(), raw)).is_err() {
        log::warn!("список изменений не сохранён");
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Step {
    #[default]
    Idle,
    Checking,
    Latest,
    Found,
    /// Скачано байт.
    Loading(u64),
    /// APK скачан и проверен.
    Ready,
    /// Ставится через `dsu`, без вопроса Android.
    Installing,
    Failed(String),
}

#[derive(Clone, Debug, Default)]
pub struct State {
    pub step: Step,
    /// Сборка новее установленной.
    pub news: Option<News>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static STOP: AtomicBool = AtomicBool::new(false);

fn own() -> MutexGuard<'static, Option<State>> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn state() -> State {
    own().clone().unwrap_or_default()
}

/// Обновляется только свой пакет: у сборок с другим именем другая подпись.
pub fn available() -> bool {
    cfg!(test) || paths().package == "dev.godtty"
}

/// Номер и имя установленной сборки.
pub fn installed() -> (u64, String) {
    static MINE: OnceLock<(u64, String)> = OnceLock::new();
    match MINE.get() {
        Some(mine) => mine.clone(),
        None => crate::android::version().map_or_else(Default::default, |v| MINE.get_or_init(|| v).clone()),
    }
}

impl News {
    fn mine(&self) -> Option<&Apk> {
        self.apk.get(std::env::consts::ARCH)
    }

    pub fn size(&self) -> u64 {
        self.mine().map_or(0, |a| a.size)
    }

    /// Подробности о сборке, а без них — то, что пришло с самим обновлением.
    pub fn release(&self) -> Release {
        let known = history().builds.iter().find(|r| r.build == self.build).cloned();
        known.unwrap_or_else(|| Release { build: self.build, date: self.date.clone(), ru: self.ru.clone(), en: self.en.clone(), commits: vec![] })
    }
}

fn parse(raw: &[u8]) -> Result<News, String> {
    let bad = || tr("Описание обновления повреждено", "The update description is damaged").to_string();
    let news: News = serde_json::from_slice(raw).map_err(|_| bad())?;
    let fits = |a: &Apk| {
        a.url.starts_with(FILES)
            && !a.url.contains("..")
            && (1..=APK_LIMIT).contains(&a.size)
            && a.sha256.len() == 64
            && a.sha256.bytes().all(|b| b.is_ascii_hexdigit())
    };
    if news.apk.values().all(fits) { Ok(news) } else { Err(bad()) }
}

pub fn folder() -> PathBuf {
    Path::new(&paths().home).join(".cache/god-terminal")
}

fn file(build: u64) -> PathBuf {
    folder().join(format!("God-Terminal-{build}.apk"))
}

fn set(core: &Shared, step: Step) {
    own().get_or_insert_default().step = step;
    lock(core).repaint();
}

/// Занимает работу за одним потоком: две загрузки писали бы в один файл.
fn begin(step: Step) -> bool {
    let mut state = own();
    let state = state.get_or_insert_default();
    if matches!(state.step, Step::Checking | Step::Loading(_) | Step::Installing) {
        return false;
    }
    state.step = step;
    true
}

/// Проверка при запуске приложения.
pub fn auto(core: &Shared) {
    if !cfg!(test) && available() && lock(core).ui.updates {
        check(core, false);
    }
}

pub fn check(core: &Shared, by_hand: bool) {
    if !begin(Step::Checking) {
        return;
    }
    lock(core).repaint();
    let core = core.clone();
    std::thread::spawn(move || {
        let mine = installed().0;
        clean(&folder(), mine);
        let step = match latest() {
            Ok(news) if mine > 0 && news.build > mine && news.mine().is_some() => {
                learn(news.build);
                let ready = news.mine().is_some_and(|a| whole(&file(news.build), a));
                // Окно открывают заново часто, об одной сборке хватит одного вопроса.
                let told = state().news.is_some_and(|old| old.build == news.build);
                let mut c = lock(&core);
                if !by_hand && !told && c.ui.skipped_build != news.build {
                    c.offer = Some(news.clone());
                }
                drop(c);
                own().get_or_insert_default().news = Some(news);
                if ready { Step::Ready } else { Step::Found }
            }
            Ok(news) => {
                // Во вшитом списке нет самой этой сборки: его пишут уже после неё.
                if news.build == mine {
                    learn(mine);
                }
                own().get_or_insert_default().news = None;
                Step::Latest
            }
            // Без сети при запуске молчим: об этом спросят в настройках.
            Err(_) if !by_hand => if state().news.is_some() { Step::Found } else { Step::Idle },
            Err(e) => Step::Failed(e),
        };
        set(&core, step);
    });
}

fn latest() -> Result<News, String> {
    parse(&download_text(LIST, LIST_LIMIT)?)
}

pub fn download_text(url: &str, limit: u64) -> Result<Vec<u8>, String> {
    let mut raw = Vec::new();
    fetch(url, 0, None, &mut |part| {
        if let Part::Bytes(bytes) = part {
            raw.extend_from_slice(bytes);
        }
        if raw.len() as u64 > limit { Err(io::ErrorKind::FileTooLarge.into()) } else { Ok(()) }
    })?;
    Ok(raw)
}

/// Убирает APK, которые уже установлены.
fn clean(folder: &Path, mine: u64) {
    for e in fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = e.file_name();
        let build = name.to_str().and_then(|n| n.strip_prefix("God-Terminal-")?.split('.').next()?.parse::<u64>().ok());
        if build.is_some_and(|b| b <= mine) {
            _ = fs::remove_file(e.path());
        }
    }
}

pub fn stop() {
    STOP.store(true, Ordering::Relaxed);
}

/// Скачивает APK и открывает установку: `dsu` — сразу, без вопроса Android.
pub fn download(core: &Shared, dsu: bool) {
    let Some(news) = state().news else { return };
    if !begin(Step::Loading(0)) {
        return;
    }
    STOP.store(false, Ordering::Relaxed);
    lock(core).repaint();
    let core = core.clone();
    std::thread::spawn(move || {
        let Some(apk) = news.mine() else { return set(&core, Step::Idle) };
        let mut shown = 0;
        let done = load(&file(news.build), apk, |url, from, sink| fetch(url, from, Some(&STOP), sink), &mut |bytes| {
            // Кадр на каждый процент, а не на каждый кусок.
            if bytes * 100 / apk.size != shown {
                shown = bytes * 100 / apk.size;
                set(&core, Step::Loading(bytes));
            }
        });
        match done {
            Ok(()) => {
                set(&core, Step::Ready);
                if dsu { install_dsu(&core) } else { install() }
            }
            Err(_) if STOP.load(Ordering::Relaxed) => set(&core, Step::Found),
            Err(e) => set(&core, Step::Failed(e)),
        }
    });
}

/// Без adb кнопка `dsu` не работает, поэтому её и не видно. Узнаётся при открытии страницы.
static DSU: AtomicBool = AtomicBool::new(false);
pub fn look_for_dsu() {
    DSU.store(crate::pages::has_adb(), Ordering::Relaxed);
}
pub fn has_dsu() -> bool {
    DSU.load(Ordering::Relaxed)
}
#[cfg(test)]
pub fn pretend_dsu(on: bool) {
    DSU.store(on, Ordering::Relaxed);
}

/// Ставит скачанное через `dsu`. Android закроет приложение, `dsu` откроет его снова.
fn install_dsu(core: &Shared) {
    let Some(news) = state().news else { return };
    if !begin(Step::Installing) {
        return;
    }
    lock(core).repaint();
    let open = format!("{}/{}", paths().package, crate::jni_bridge::CLASS);
    let apk = file(news.build).to_string_lossy().into_owned();
    let result = crate::pages::output(&["dsu", "install", "--open", &open, &apk]);
    // Сюда доходит только неудача: после установки этого процесса уже нет.
    set(core, match result {
        Ok(_) => Step::Latest,
        Err(why) => Step::Failed(dsu_error(&why)),
    });
}

/// Ответ `pm` и `dsu` словами.
fn dsu_error(raw: &str) -> String {
    let has = |s: &str| raw.contains(s);
    if has("USER_RESTRICTED") {
        tr("Телефон запретил установку. Включите «Установка через USB» в «Для разработчиков»", "The phone refused. Turn on “Install via USB” in Developer options").into()
    } else if has("UPDATE_INCOMPATIBLE") {
        tr("Стоит сборка с другой подписью, поверх неё эта не встанет", "The installed build has another signature, this one cannot replace it").into()
    } else if has("INSUFFICIENT_STORAGE") {
        tr("На телефоне не хватает места", "Not enough space on the phone").into()
    } else if let Some(at) = raw.find("INSTALL_") {
        let code: String = raw[at..].chars().take_while(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == '_').collect();
        trf!("Android отказал: {code}", "Android refused: {code}")
    } else if has("Failed to parse") {
        tr("Файл повреждён или это не APK", "The file is damaged or is not an APK").into()
    } else if !raw.trim_start().starts_with("dsu:") && !raw.trim().is_empty() {
        raw.trim().chars().take(200).collect()
    } else {
        tr("dsu не подключился. Включите беспроводную отладку, она настраивается в «Привилегированном шелле»", "dsu could not connect. Turn on wireless debugging, see “Privileged shell” in the settings").into()
    }
}

/// Открывает установщик Android, решает пользователь.
pub fn install() {
    if let Some(news) = state().news {
        crate::intake::install(&file(news.build));
    }
}

/// Пишет рядом с именем `.part`, после обрыва продолжает с того же места. Готовый файл появляется только с верной суммой.
fn load(path: &Path, apk: &Apk, get: impl Fn(&str, u64, Sink) -> Result<(), String>, progress: &mut dyn FnMut(u64)) -> Result<(), String> {
    if whole(path, apk) {
        return Ok(());
    }
    let part = path.with_extension("part");
    let say = |e: io::Error| trf!("Не удалось записать: {e}", "Could not save: {e}");
    path.parent().map_or(Ok(()), fs::create_dir_all).map_err(say)?;
    let mut out = fs::OpenOptions::new().create(true).append(true).open(&part).map_err(say)?;
    let mut have = out.metadata().map_err(say)?.len();
    if have > apk.size {
        out.set_len(0).map_err(say)?;
        have = 0;
    }
    if have < apk.size {
        get(&apk.url, have, &mut |piece| {
            match piece {
                Part::From(at) if at == have => {}
                // Сервер начал сначала.
                Part::From(_) => {
                    out.set_len(0)?;
                    have = 0;
                }
                Part::Bytes(bytes) => {
                    have += bytes.len() as u64;
                    if have > apk.size {
                        return Err(io::ErrorKind::FileTooLarge.into());
                    }
                    out.write_all(bytes)?;
                    progress(have);
                }
            }
            Ok(())
        })?;
    }
    out.sync_all().map_err(say)?;
    if have < apk.size {
        return Err(tr("Загрузка прервалась. Нажмите ещё раз, она продолжится", "The download was interrupted. Tap again to continue").into());
    }
    if !whole(&part, apk) {
        _ = fs::remove_file(&part);
        return Err(tr("Файл повреждён, скачайте ещё раз", "The file is damaged, download it again").into());
    }
    fs::rename(&part, path).map_err(say)
}

/// Файл скачан целиком, и сумма совпала.
fn whole(path: &Path, apk: &Apk) -> bool {
    let sum = || -> io::Result<String> {
        let mut file = fs::File::open(path)?;
        if file.metadata()?.len() != apk.size {
            return Ok(String::new());
        }
        let (mut hash, mut buffer) = (Sha256::new(), vec![0; 1 << 16]);
        loop {
            match file.read(&mut buffer)? {
                0 => break,
                n => hash.update(&buffer[..n]),
            }
        }
        Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
    };
    sum().is_ok_and(|s| s.eq_ignore_ascii_case(&apk.sha256))
}

/// Сборка с подробностями, как после `learn`.
#[cfg(test)]
pub fn pretend_log() {
    let raw = r#"{"builds": [{"build": 9056, "date": "2026-12-27",
        "ru": "+ Программы Arch находят сайты на любом телефоне\n+ Статические программы запускают программы Arch\n! Python: multiprocessing и подпроцессы на старых Android\n• Шим работает раньше библиотек программы",
        "en": "+ Arch programs find sites on any phone\n+ Static programs start Arch programs\n! Python: multiprocessing and subprocesses on older Android\n• The shim is ready before the libraries of a program",
        "commits": [{"id": "0a1b2c3d", "date": "2026-12-27", "title": "Шим: DNS, общая память и запуск из статических программ", "by": ["CrafterMinecrafter", "Claude Opus 5.6"]},
                    {"id": "4e5f6a7b", "date": "2026-12-27", "title": "Страница обновления на HTML", "by": ["CrafterMinecrafter", "Claude Opus 5.6"]}]}]}"#;
    let all = join(read_log(include_bytes!("../changelog.json")), read_log(raw.as_bytes()));
    assert_eq!(all.builds[0].build, 9056);
    *HISTORY.lock().unwrap() = Some(Arc::new(all));
}

#[cfg(test)]
pub fn sample() -> News {
    let apk = Apk { url: format!("{FILES}x/y.apk"), size: 64 << 20, sha256: "0".repeat(64) };
    News {
        build: 9056,
        date: "2026-12-27".into(),
        ru: "• nvim и другие программы работают на старых Android\n• Виджеты над терминалом".into(),
        en: "• nvim and other programs work on older Android\n• Widgets above the terminal".into(),
        apk: [(std::env::consts::ARCH.to_string(), apk)].into(),
    }
}

#[cfg(test)]
pub fn pretend(step: Step, news: bool) {
    *own() = Some(State { step, news: news.then(sample) });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sum(data: &[u8]) -> String {
        Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn only_our_files_are_accepted() {
        let list = |url: &str, size: u64, sum: &str| {
            parse(format!(r#"{{"build": 51, "ru": "а", "apk": {{"aarch64": {{"url": "{url}", "size": {size}, "sha256": "{sum}"}}}}}}"#).as_bytes())
        };
        let good = "a".repeat(64);
        assert_eq!(list(&format!("{FILES}t/a.apk"), 5, &good).unwrap().build, 51);
        for (url, size, sum) in [
            ("https://evil.test/a.apk".to_string(), 5, good.as_str()),
            ("http://github.com/god-termux/god-termux/releases/download/t/a.apk".into(), 5, &good),
            (format!("{FILES}../../../../x/a.apk"), 5, &good),
            (format!("{FILES}t/a.apk"), 0, &good),
            (format!("{FILES}t/a.apk"), APK_LIMIT + 1, &good),
            (format!("{FILES}t/a.apk"), 5, "12"),
        ] {
            assert!(list(&url, size, sum).is_err(), "{url} {size} {sum}");
        }
        assert!(parse(b"<html>404").is_err());
        // Сборки для этого процессора может не быть.
        assert!(parse(br#"{"build": 60}"#).unwrap().mine().is_none());
    }

    /// Файл в самой ветке: приложение не примет его, если `release.sh` напишет что-то не то.
    #[test]
    fn our_own_list_is_valid() {
        let raw = fs::read(Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("update.json")).unwrap();
        let news = parse(&raw).unwrap();
        assert!(LIST.contains(BRANCH) && !news.ru.is_empty() && !news.en.is_empty());
    }

    #[test]
    fn our_own_changelog_is_valid() {
        let log = read_log(include_bytes!("../changelog.json"));
        for person in log.people.values() {
            assert!(person_url(&person.login).is_some() && log.face(&person.login).is_some(), "{}", person.login);
        }
        assert!(log.people.len() > 1 && log.face("никто").is_none() && person_url("a/../b").is_none() && person_url("").is_none());
        let own = log.builds;
        assert!(!own.is_empty() && own.windows(2).all(|w| w[0].build > w[1].build));
        for r in &own {
            assert!(!r.notes(false).is_empty() && r.notes(true).len() == r.notes(false).len() && !r.commits.is_empty(), "{}", r.build);
            assert!(r.en.lines().all(|l| l.len() <= 500), "переводчик не возьмёт строку: {}", r.build);
            assert!(r.commits.iter().all(|c| commit_url(&c.id).is_some() && !c.by.is_empty() && c.by.iter().all(|n| !n.contains('@'))));
        }
        assert!(commit_url("../../evil").is_none() && commit_url("").is_none());
        // Скачанное важнее вшитого, порядок от новых к старым.
        let one = |build, ru: &str| Release { build, ru: ru.into(), ..Default::default() };
        let log = |builds| Log { builds, ..Default::default() };
        let all = join(log(vec![one(2, "а"), one(1, "б")]), log(vec![one(3, "+ в"), one(2, "! г")])).builds;
        assert_eq!(all.iter().map(|r| r.build).collect::<Vec<_>>(), [3, 2, 1]);
        assert_eq!((all[0].notes(false), all[1].notes(false)), (vec![(Kind::New, "в")], vec![(Kind::Fix, "г")]));
        assert!(read_log(b"<html>").builds.is_empty());
    }

    #[test]
    fn dsu_failures_are_explained() {
        crate::i18n::set(crate::i18n::Lang::Ru);
        assert!(dsu_error("Failure [INSTALL_FAILED_USER_RESTRICTED: Install canceled by user]").contains("через USB"));
        assert_eq!(dsu_error("Failure [INSTALL_PARSE_FAILED_NOT_APK: Failed to parse]"), "Android отказал: INSTALL_PARSE_FAILED_NOT_APK");
        assert!(dsu_error("Exception occurred\nError: Failed to parse APK file: /x").contains("не APK"));
        assert_eq!(dsu_error("Error: no space\n"), "Error: no space");
        assert!(dsu_error("dsu: Нет подключённого ADB.").contains("беспроводную отладку"));
    }

    #[test]
    fn download_continues_and_is_verified() {
        let dir = std::env::temp_dir().join(format!("god-update-{}", std::process::id()));
        let path = dir.join("God-Terminal-52.apk");
        let data: Vec<u8> = (0..200_000u32).map(|i| (i * 7 % 251) as u8).collect();
        let apk = Apk { url: String::new(), size: data.len() as u64, sha256: sum(&data) };
        // Связь рвётся на середине.
        let half = |_: &str, from: u64, sink: Sink| {
            sink(Part::From(from)).and_then(|()| sink(Part::Bytes(&data[..100_000]))).map_err(|e| e.to_string())
        };
        assert!(load(&path, &apk, half, &mut |_| {}).is_err() && !path.exists());
        // Продолжается с того же места.
        let mut last = 0;
        let rest = |_: &str, from: u64, sink: Sink| {
            assert_eq!(from, 100_000);
            sink(Part::From(from)).and_then(|()| sink(Part::Bytes(&data[from as usize..]))).map_err(|e| e.to_string())
        };
        load(&path, &apk, rest, &mut |n| last = n).unwrap();
        assert!(last == apk.size && fs::read(&path).unwrap() == data);
        // Готовый файл второй раз не качается.
        load(&path, &apk, |_, _, _| panic!("лишняя загрузка"), &mut |_| {}).unwrap();

        // Сервер не умеет продолжать и отдаёт всё сначала.
        fs::remove_file(&path).unwrap();
        fs::write(path.with_extension("part"), b"old").unwrap();
        let whole_file = |_: &str, _: u64, sink: Sink| sink(Part::From(0)).and_then(|()| sink(Part::Bytes(&data))).map_err(|e| e.to_string());
        load(&path, &apk, whole_file, &mut |_| {}).unwrap();
        assert!(fs::read(&path).unwrap() == data);

        // Подменённый и слишком длинный файлы не проходят.
        fs::remove_file(&path).unwrap();
        let other = |_: &str, _: u64, sink: Sink| sink(Part::From(0)).and_then(|()| sink(Part::Bytes(&vec![1; 200_000]))).map_err(|e| e.to_string());
        assert!(load(&path, &apk, other, &mut |_| {}).is_err() && !path.exists() && !path.with_extension("part").exists());
        let long = |_: &str, _: u64, sink: Sink| sink(Part::From(0)).and_then(|()| sink(Part::Bytes(&vec![1; 200_001]))).map_err(|e| e.to_string());
        assert!(load(&path, &apk, long, &mut |_| {}).is_err() && !path.exists());

        // Установленные сборки убираются, новые остаются.
        for name in ["God-Terminal-51.apk", "God-Terminal-52.apk", "God-Terminal-53.part", "other"] {
            fs::write(dir.join(name), "").unwrap();
        }
        clean(&dir, 52);
        let mut left: Vec<_> = fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        left.sort();
        assert_eq!(left, ["God-Terminal-53.part", "other"]);
        fs::remove_dir_all(dir).unwrap();
    }
}
