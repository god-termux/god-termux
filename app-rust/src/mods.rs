//! Моды: обычные программы, которые приложение скачивает из каталогов, запускает и слушает через `api`.
//!
//! Мод — папка `~/.termux/mods/ИМЯ` с `mod.json`. Каталог лежит в репозитории, сначала известен один,
//! `god-termux/mods`, другие добавляет пользователь. Рядом с `mod.json` в `.source` записано, откуда мод.
//! Скачанный мод выключен, пока его не включат. Имена включённых лежат среди настроек, в `Ui::mods`.
use crate::{api::Server, i18n::tr, lock, pages::termux_command, paths::paths, Shared};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Read, Write},
    os::unix::{fs::OpenOptionsExt, process::{CommandExt, ExitStatusExt}},
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

pub const OURS: &str = "https://god-termux.github.io/mods/";
const LIST: &str = "v2/index.json";
const LIST_LIMIT: u64 = 1 << 20;
/// Самый большой архив и самый большой мод после распаковки.
const MAX_ARCHIVE: u64 = 32 << 20;
const MAX_MOD: u64 = 128 << 20;
/// Список не просят у сети чаще.
const FRESH: Duration = Duration::from_secs(600);
/// Мод, который падает раньше, считается сломанным.
const QUICK: Duration = Duration::from_secs(30);
const TRIES: u32 = 3;
/// Сколько ждать после просьбы закончить.
const PATIENCE: Duration = Duration::from_secs(2);

/// Надпись на одном языке или на обоих: `"текст"` или `{"ru": …, "en": …}`.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum Words {
    Same(String),
    Both { ru: String, en: String },
}

impl Default for Words {
    fn default() -> Self {
        Words::Same(String::new())
    }
}

impl Words {
    pub fn text(&self) -> &str {
        match self {
            Words::Same(text) => text,
            Words::Both { ru, en } => if crate::i18n::english() { en } else { ru },
        }
    }
}

/// Строка на странице мода.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(tag = "is", rename_all = "lowercase")]
pub enum Item {
    Title { text: Words },
    Text {
        text: Words,
        #[serde(default)]
        tone: Tone,
    },
    /// Адрес, ключ или команда: моноширинным шрифтом.
    Code { text: String },
    Button {
        id: String,
        text: Words,
        #[serde(default)]
        main: bool,
    },
    Switch {
        id: String,
        text: Words,
        #[serde(default)]
        about: Words,
        on: bool,
    },
}

pub type Card = Vec<Item>;

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Tone {
    #[default]
    Plain,
    Ok,
    Warn,
    Error,
}

/// `mod.json`. В каталоге те же поля, кроме `run`.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Manifest {
    pub name: String,
    pub version: u64,
    pub icon: String,
    pub title: Words,
    pub about: Words,
    /// Программа и её аргументы. Имя с `/` ищется в папке мода, без него — в `$PREFIX/bin`.
    run: Vec<String>,
}

/// Откуда берутся моды.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Repo {
    /// Адрес, от которого считается `v2/index.json`, с `/` на конце.
    pub at: String,
    pub on: bool,
}

pub fn repos() -> Vec<Repo> {
    vec![Repo { at: OURS.into(), on: true }]
}

/// Понимает `владелец/репозиторий`, ссылку на GitHub и адрес самого каталога.
pub fn address(text: &str) -> Option<String> {
    let text = text.trim();
    let host = |h: &str| h.contains('.') && h.bytes().all(|b| b.is_ascii_alphanumeric() || b".-:".contains(&b));
    let part = |p: &str| !p.is_empty() && p != "." && p != ".." && p.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-~".contains(&b));
    let github = match text.strip_prefix("https://") {
        Some(rest) => rest.strip_prefix("github.com/"),
        None => Some(text.strip_prefix("github.com/").unwrap_or(text)),
    };
    if let Some(path) = github {
        let (owner, name) = path.trim_end_matches('/').split_once('/')?;
        let (owner, name) = (owner.to_ascii_lowercase(), name.strip_suffix(".git").unwrap_or(name));
        let site = format!("{owner}.github.io");
        if !part(&owner) || !host(&site) || !part(name) {
            return None;
        }
        return Some(if name.eq_ignore_ascii_case(&site) { format!("https://{site}/") } else { format!("https://{site}/{name}/") });
    }
    let rest = text.strip_prefix("https://")?;
    let rest = rest.strip_suffix(LIST).or_else(|| rest.strip_suffix("index.json")).unwrap_or(rest);
    let mut parts = rest.trim_end_matches('/').split('/');
    let all = parts.next().is_some_and(host) && parts.all(part);
    all.then(|| format!("https://{}/", rest.trim_end_matches('/')))
}

/// Имя репозитория для людей: `владелец/репозиторий`, если он на GitHub.
pub fn title(at: &str) -> String {
    let short = at.trim_start_matches("https://").trim_end_matches('/');
    match short.split_once(".github.io") {
        Some((owner, "")) => format!("{owner}/{owner}.github.io"),
        Some((owner, name)) if !name[1..].contains('/') => format!("{owner}{name}"),
        _ => short.into(),
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
struct File {
    url: String,
    size: u64,
    sha256: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Offer {
    #[serde(flatten)]
    pub about: Manifest,
    /// Архив для каждого процессора или один на всех, `any`.
    files: BTreeMap<String, File>,
    /// Из какого репозитория.
    #[serde(skip)]
    pub from: String,
}

impl Offer {
    fn file(&self) -> Option<&File> {
        self.files.get(std::env::consts::ARCH).or_else(|| self.files.get("any"))
    }

    pub fn size(&self) -> u64 {
        self.file().map_or(0, |f| f.size)
    }
}

/// Установленный мод. У сломанного вместо описания причина.
#[derive(Clone, Debug, PartialEq)]
pub struct Installed {
    pub about: Manifest,
    /// Репозиторий, пусто у положенного руками.
    pub from: String,
    pub broken: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum State {
    #[default]
    Off,
    Running,
    /// Сделал своё дело и закончил.
    Done,
    Failed(String),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum List {
    #[default]
    Unknown,
    Loading,
    Ready,
}

struct Live {
    server: Arc<Server>,
    process: Arc<Process>,
    cards: Vec<Card>,
    state: State,
}

/// Моды в общем состоянии приложения.
pub struct Slot {
    /// Папка с модами, их настройками и сокетами. У тестов свои.
    places: Places,
    live: BTreeMap<String, Live>,
    installed: Vec<Installed>,
    offers: Vec<Offer>,
    list: List,
    asked: Option<Instant>,
    /// Репозитории, которые не ответили, и почему.
    silent: BTreeMap<String, String>,
    /// Что сейчас скачивается и что не вышло.
    busy: BTreeSet<String>,
    errors: BTreeMap<String, String>,
}

#[derive(Clone)]
struct Places {
    mods: PathBuf,
    data: PathBuf,
    run: PathBuf,
}

impl Places {
    fn log(&self, name: &str) -> PathBuf {
        self.run.join(format!("{name}.log"))
    }
}

impl Default for Slot {
    fn default() -> Self {
        #[cfg(not(test))]
        let places = {
            let home = Path::new(&paths().home);
            Places { mods: home.join(".termux/mods"), data: home.join(".config/god-termux/mods"), run: Path::new(paths().prefix()).join("var/run/god-mods") }
        };
        #[cfg(test)]
        let places = test::places();
        Slot { places, live: BTreeMap::new(), installed: Vec::new(), offers: Vec::new(), list: List::Unknown, asked: None, silent: BTreeMap::new(), busy: BTreeSet::new(), errors: BTreeMap::new() }
    }
}

/// Всё, что рисуют страницы модов.
#[derive(Clone, Debug, Default)]
pub struct View {
    pub installed: Vec<Row>,
    pub offers: Vec<Offer>,
    pub list: List,
    pub repos: Vec<Repo>,
    pub silent: BTreeMap<String, String>,
    pub busy: BTreeSet<String>,
    pub errors: BTreeMap<String, String>,
}

#[derive(Clone, Debug)]
pub struct Row {
    pub it: Installed,
    pub on: bool,
    pub state: State,
    pub cards: Vec<Card>,
    /// Сколько скачивать, если в каталоге есть версия новее.
    pub update: Option<u64>,
}

impl Slot {
    /// Что-то изменилось в терминале. Без включённых модов здесь пусто.
    pub fn poke(&self) {
        self.live.values().for_each(|l| l.server.poke());
    }

    pub fn watched(&self) -> bool {
        self.live.values().any(|l| l.server.watched())
    }

    /// Мод прислал свою страницу. Уже выключенный её не меняет.
    pub fn show(&mut self, from: &Server, cards: Vec<Card>) {
        if let Some(live) = self.live.get_mut(from.name()).filter(|l| std::ptr::eq(&*l.server, from)) {
            live.cards = cards;
        }
    }

    pub fn view(&self, ui: &crate::state::Ui) -> View {
        let rows = self.installed.iter().map(|it| {
            let name = &it.about.name;
            let live = self.live.get(name);
            let newer = self.offers.iter().find(|o| o.about.name == *name && o.from == it.from && o.about.version > it.about.version);
            Row {
                it: it.clone(),
                on: ui.mods.contains(name),
                state: live.map(|l| l.state.clone()).unwrap_or_default(),
                cards: live.map(|l| l.cards.clone()).unwrap_or_default(),
                update: newer.map(Offer::size),
            }
        });
        let new = |o: &&Offer| !self.installed.iter().any(|i| i.about.name == o.about.name);
        View {
            installed: rows.collect(),
            offers: self.offers.iter().filter(new).cloned().collect(),
            list: self.list.clone(),
            repos: ui.mod_repos.clone(),
            silent: self.silent.clone(),
            busy: self.busy.clone(),
            errors: self.errors.clone(),
        }
    }

    /// Страницу мода открыли: он может обновить на ней то, что успело устареть.
    pub fn opened(&self, name: &str) {
        self.tell(name, serde_json::json!({"page": true}));
    }

    pub fn tell(&self, name: &str, event: serde_json::Value) {
        if let Some(live) = self.live.get(name) {
            live.server.tell(event);
        }
    }

    #[cfg(test)]
    pub fn pretend_server(&mut self, server: Arc<Server>) {
        let live = Live { server: server.clone(), process: Default::default(), cards: Vec::new(), state: State::Running };
        self.live.insert(server.name().into(), live);
    }

    #[cfg(test)]
    pub fn cards(&self, name: &str) -> &[Card] {
        &self.live[name].cards
    }

    #[cfg(test)]
    pub fn pretend(&mut self, manifest: &str, cards: &str, offers: &str) {
        let about: Manifest = serde_json::from_str(manifest).unwrap();
        (self.offers, self.list, self.asked) = (parse(offers.as_bytes(), OURS).unwrap(), List::Ready, Some(Instant::now()));
        let path = self.places.run.join("pretend.sock");
        fs::create_dir_all(&self.places.run).unwrap();
        let server = Server::quiet(&about.name, &path).unwrap();
        let live = Live { server, process: Default::default(), cards: serde_json::from_str(cards).unwrap(), state: State::Running };
        self.live.insert(about.name.clone(), live);
        let dir = self.places.mods.join(&about.name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("mod.json"), manifest).unwrap();
        fs::write(dir.join(SOURCE), OURS).unwrap();
        self.installed = installed(&self.places.mods);
    }
}

/// Файл в папке мода, в нём адрес репозитория.
const SOURCE: &str = ".source";

/// Имя мода идёт в пути и адреса.
pub fn valid(name: &str) -> bool {
    (1..=32).contains(&name.len()) && !name.starts_with('-') && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

// ---- на диске ---------------------------------------------------------------------------------

fn read(dir: &Path, name: &str) -> Result<Manifest, String> {
    let raw = fs::read(dir.join("mod.json")).map_err(|e| format!("mod.json: {e}"))?;
    let about: Manifest = serde_json::from_slice(&raw).map_err(|e| format!("mod.json: {e}"))?;
    if about.name != name {
        return Err(tr("Имя в mod.json не совпадает с именем папки", "The name in mod.json differs from the folder name").into());
    }
    if about.run.first().is_none_or(String::is_empty) {
        return Err(tr("В mod.json нет run. Моды старого формата не запускаются", "mod.json has no run. Mods of the old format do not start").into());
    }
    Ok(about)
}

fn installed(dir: &Path) -> Vec<Installed> {
    let names = fs::read_dir(dir).into_iter().flatten().flatten().filter(|e| e.path().is_dir());
    let mut names: Vec<String> = names.filter_map(|e| e.file_name().into_string().ok()).filter(|n| valid(n)).collect();
    names.sort();
    names
        .into_iter()
        .map(|name| {
            let from = fs::read_to_string(dir.join(&name).join(SOURCE)).unwrap_or_default();
            match read(&dir.join(&name), &name) {
                Ok(about) => Installed { about, from, broken: String::new() },
                Err(broken) => Installed { about: Manifest { title: Words::Same(name.clone()), name, ..Default::default() }, from, broken },
            }
        })
        .collect()
}

/// Перечитывает папку модов.
pub fn reload(core: &Shared) {
    let dir = lock(core).mod_host.places.mods.clone();
    let all = installed(&dir);
    let mut c = lock(core);
    c.mod_host.installed = all;
    c.repaint();
}

/// Распаковывает `tar.gz`. Моду хватает файлов и папок; ссылки, устройства и выход наружу — повод отказать.
fn unpack(from: impl Read, to: &Path) -> io::Result<()> {
    let bad = |text: &str| io::Error::new(io::ErrorKind::InvalidData, format!("tar: {text}"));
    let mut tar = flate2::read::GzDecoder::new(from).take(MAX_MOD);
    let mut header = [0u8; 512];
    loop {
        tar.read_exact(&mut header)?;
        if header[0] == 0 {
            return Ok(());
        }
        let text = |at: std::ops::Range<usize>| std::str::from_utf8(&header[at]).map(|t| t.split('\0').next().unwrap_or_default().trim());
        let number = |at| text(at).ok().and_then(|t| u64::from_str_radix(t, 8).ok()).ok_or_else(|| bad("number"));
        let name = text(0..100).map_err(|_| bad("name"))?;
        // Длинные имена лежат ещё и в другом поле, таких здесь не бывает.
        let inside = Path::new(name).components().all(|c| matches!(c, std::path::Component::Normal(_)));
        if !inside || header[345] != 0 {
            return Err(bad(name));
        }
        let (path, size) = (to.join(name), number(124..136)?);
        match header[156] {
            b'5' => fs::create_dir_all(&path)?,
            0 | b'0' => {
                if let Some(dir) = path.parent() {
                    fs::create_dir_all(dir)?;
                }
                let mode = if number(100..108)? & 0o100 != 0 { 0o755 } else { 0o644 };
                let mut out = fs::OpenOptions::new().write(true).create_new(true).mode(mode).open(&path)?;
                if io::copy(&mut (&mut tar).take(size), &mut out)? != size {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
                let rest = size.next_multiple_of(512) - size;
                if io::copy(&mut (&mut tar).take(rest), &mut io::sink())? != rest {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
            }
            _ => return Err(bad(name)),
        }
    }
}

// ---- каталог ----------------------------------------------------------------------------------

fn parse(raw: &[u8], from: &str) -> Result<Vec<Offer>, String> {
    #[derive(Deserialize)]
    struct Index {
        mods: Vec<serde_json::Value>,
    }
    let index: Index = serde_json::from_slice(raw).map_err(|e| e.to_string())?;
    // Один непонятный мод, например для будущей версии приложения, не прячет остальные.
    let all = index.mods.into_iter().filter_map(|m| serde_json::from_value::<Offer>(m).ok());
    Ok(all
        .map(|mut o| {
            // Адрес файла обычно короткий, от самого каталога.
            o.files.values_mut().filter(|f| !f.url.contains("://")).for_each(|f| f.url.insert_str(0, from));
            Offer { from: from.into(), ..o }
        })
        .filter(|o| {
            let good = |f: &File| f.url.starts_with("https://") && (1..=MAX_ARCHIVE).contains(&f.size) && f.sha256.len() == 64;
            valid(&o.about.name) && o.file().is_some_and(good)
        })
        .collect())
}

/// Узнаёт, что есть в каталогах. `now` — не глядя на то, давно ли спрашивали.
pub fn look(core: &Shared, now: bool) {
    let repos: Vec<String> = {
        let mut c = lock(core);
        let repos = c.ui.mod_repos.iter().filter(|r| r.on).map(|r| r.at.clone()).collect();
        let host = &mut c.mod_host;
        let fresh = host.list == List::Ready && host.asked.is_some_and(|at| at.elapsed() < FRESH);
        if host.list == List::Loading || (fresh && !now) || cfg!(test) {
            return;
        }
        (host.list, host.asked) = (List::Loading, Some(Instant::now()));
        c.repaint();
        repos
    };
    let core = core.clone();
    thread::spawn(move || {
        // Один медленный репозиторий не задерживает остальные.
        let asks: Vec<_> = repos.iter().cloned().map(|at| thread::spawn(move || {
            let found = crate::update::download_text(&format!("{at}{LIST}"), LIST_LIMIT).and_then(|raw| parse(&raw, &at));
            (at, found)
        })).collect();
        let (mut offers, mut silent) = (Vec::new(), BTreeMap::new());
        for (at, found) in asks.into_iter().filter_map(|a| a.join().ok()) {
            match found {
                Ok(mut found) => offers.append(&mut found),
                Err(e) => _ = silent.insert(at, e),
            }
        }
        let mut c = lock(&core);
        // Пока список шёл, репозиторий могли убрать или добавить.
        let on = |at: &str| c.ui.mod_repos.iter().any(|r| r.on && r.at == at);
        offers.retain(|o| on(&o.from));
        let missed = c.ui.mod_repos.iter().any(|r| r.on && !repos.contains(&r.at));
        let host = &mut c.mod_host;
        // Кто не ответил, того при следующем открытии страницы спросят снова.
        if !silent.is_empty() {
            host.asked = None;
        }
        (host.offers, host.silent, host.list) = (offers, silent, List::Ready);
        c.repaint();
        drop(c);
        if missed {
            look(&core, true);
        }
    });
}

/// Добавляет репозиторий. `false`, если в тексте нет адреса.
pub fn add_repo(core: &Shared, text: &str) -> bool {
    let Some(at) = address(text) else { return false };
    change_repos(core, |all| match all.iter_mut().find(|r| r.at == at) {
        Some(known) => known.on = true,
        None => all.push(Repo { at, on: true }),
    });
    true
}

/// Меняет список репозиториев. Уже поставленные из них моды остаются.
pub fn change_repos(core: &Shared, change: impl FnOnce(&mut Vec<Repo>)) {
    {
        let mut c = lock(core);
        change(&mut c.ui.mod_repos);
        c.save_state();
        let on: BTreeSet<String> = c.ui.mod_repos.iter().filter(|r| r.on).map(|r| r.at.clone()).collect();
        c.mod_host.offers.retain(|o| on.contains(&o.from));
        c.mod_host.silent.retain(|at, _| on.contains(at));
        c.repaint();
    }
    look(core, true);
}

/// Ставит мод из каталога или обновляет его. Включённый после этого запускается снова.
pub fn install(core: &Shared, from: &str, name: &str) {
    let (offer, places) = {
        let mut c = lock(core);
        let Some(offer) = c.mod_host.offers.iter().find(|o| o.about.name == name && o.from == from).cloned() else { return };
        if !c.mod_host.busy.insert(name.into()) {
            return;
        }
        c.mod_host.errors.remove(name);
        c.repaint();
        (offer, c.mod_host.places.clone())
    };
    let (core, name) = (core.clone(), name.to_string());
    thread::spawn(move || {
        let ready = prepare(&offer, &places, crate::update::download_text);
        let done = ready.and_then(|new| {
            stop(&core, &name);
            replace(&new, &places.mods.join(&name)).map_err(|e| e.to_string())
        });
        {
            let mut c = lock(&core);
            c.mod_host.busy.remove(&name);
            if let Err(e) = done {
                c.mod_host.errors.insert(name.clone(), e);
            }
        }
        reload(&core);
        start(&core);
    });
}

/// Скачивает и распаковывает мод рядом с установленными, в папку с точкой в начале.
fn prepare(offer: &Offer, places: &Places, get: impl Fn(&str, u64) -> Result<Vec<u8>, String>) -> Result<PathBuf, String> {
    let file = offer.file().ok_or("arch")?;
    let raw = get(&file.url, file.size)?;
    let sum: String = Sha256::digest(&raw).iter().map(|b| format!("{b:02x}")).collect();
    if raw.len() as u64 != file.size || !sum.eq_ignore_ascii_case(&file.sha256) {
        return Err(tr("Файл повреждён, скачайте ещё раз", "The file is damaged, download it again").into());
    }
    let new = places.mods.join(format!(".{}.new", offer.about.name));
    let result = (|| {
        remove(&new).map_err(|e| e.to_string())?;
        fs::create_dir_all(&new).map_err(|e| e.to_string())?;
        unpack(&raw[..], &new).map_err(|e| e.to_string())?;
        match read(&new, &offer.about.name)?.version {
            v if v == offer.about.version => fs::write(new.join(SOURCE), &offer.from).map_err(|e| e.to_string()),
            v => Err(format!("version {v}")),
        }
    })();
    if result.is_err() {
        _ = fs::remove_dir_all(&new);
    }
    result.map(|()| new)
}

fn remove(dir: &Path) -> io::Result<()> {
    match fs::remove_dir_all(dir) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Ставит новую папку на место старой. Если не вышло, старая остаётся.
fn replace(new: &Path, at: &Path) -> io::Result<()> {
    let old = new.with_extension("old");
    remove(&old)?;
    let had = at.symlink_metadata().is_ok();
    if had {
        fs::rename(at, &old)?;
    }
    if let Err(e) = fs::rename(new, at) {
        if had {
            _ = fs::rename(&old, at);
        }
        return Err(e);
    }
    _ = remove(&old);
    Ok(())
}

/// Удаляет мод вместе с его настройками.
pub fn delete(core: &Shared, name: &str) {
    if !valid(name) {
        return;
    }
    turn(core, name, false);
    let (core, name) = (core.clone(), name.to_string());
    thread::spawn(move || {
        let places = lock(&core).mod_host.places.clone();
        let done = remove(&places.mods.join(&name)).and_then(|()| remove(&places.data.join(&name)));
        _ = fs::remove_file(places.log(&name));
        let mut c = lock(&core);
        match done {
            Ok(()) => _ = c.mod_host.errors.remove(&name),
            Err(e) => _ = c.mod_host.errors.insert(name, e.to_string()),
        }
        drop(c);
        reload(&core);
    });
}

// ---- запуск -----------------------------------------------------------------------------------

/// Процесс мода. Номер живёт здесь, только пока Android не мог отдать его другой программе.
#[derive(Default)]
struct Process(Mutex<Option<i32>>);

impl Process {
    /// Шлёт сигнал моду и всему, что он запустил.
    fn kill(&self, signal: i32) {
        let pid = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(pid) = *pid {
            // SAFETY: обычный вызов с номером своей же группы процессов.
            unsafe { libc::kill(-pid, signal) };
        }
    }

    /// Запускает программу и ждёт, пока она закончит.
    fn run(&self, mut command: Command, server: &Server) -> io::Result<ExitStatus> {
        // Мод не должен пережить приложение, даже если Android закроет его без предупреждения.
        // SAFETY: между `fork` и `exec` выполняется один системный вызов.
        unsafe {
            command.pre_exec(|| match libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) {
                0 => Ok(()),
                _ => Err(io::Error::last_os_error()),
            });
        }
        let mut child = command.process_group(0).spawn()?;
        let pid = child.id() as i32;
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(pid);
        // Выключить могли, пока процесс запускался, и тогда сигнал его не застал.
        if server.stopped() {
            self.kill(libc::SIGKILL);
        }
        // `WNOWAIT` оставляет номер занятым: забирает его `child.wait` уже под замком.
        // SAFETY: `info` жив всё время вызова, процесс свой.
        let waited = unsafe {
            let mut info: libc::siginfo_t = std::mem::zeroed();
            loop {
                let r = libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, libc::WEXITED | libc::WNOWAIT);
                if r == 0 || io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                    break r;
                }
            }
        };
        if waited == 0 {
            // То, что мод запустил и не закрыл.
            self.kill(libc::SIGKILL);
        }
        let mut pid = self.0.lock().unwrap_or_else(|e| e.into_inner());
        *pid = None;
        child.wait()
    }
}

/// Включает или выключает мод.
pub fn turn(core: &Shared, name: &str, on: bool) {
    {
        let mut c = lock(core);
        let changed = if on { c.ui.mods.insert(name.into()) } else { c.ui.mods.remove(name) };
        if changed {
            c.save_state();
        }
        c.mod_host.errors.remove(name);
        c.repaint();
    }
    // Сломанный мод выключают и включают, чтобы попробовать снова.
    stop(core, name);
    if on {
        start(core);
    }
}

fn stop(core: &Shared, name: &str) {
    let Some(live) = lock(core).mod_host.live.remove(name) else { return };
    live.server.stop();
    live.process.kill(libc::SIGTERM);
    thread::spawn(move || {
        thread::sleep(PATIENCE);
        live.process.kill(libc::SIGKILL);
    });
}

/// Запускает включённые моды, которые ещё не работают.
pub fn start(core: &Shared) {
    let mut c = lock(core);
    let idle: Vec<String> = c.ui.mods.iter().filter(|n| valid(n) && !c.mod_host.live.contains_key(*n) && !c.mod_host.busy.contains(*n)).cloned().collect();
    let places = c.mod_host.places.clone();
    for name in idle {
        let dir = places.mods.join(&name);
        if !dir.is_dir() {
            continue;
        }
        let begin = read(&dir, &name).and_then(|about| {
            let server = Server::start(core, &name, &places.run.join(format!("{name}.sock"))).map_err(|e| e.to_string())?;
            Ok((about, server))
        });
        match begin {
            Ok((about, server)) => {
                let process = Arc::new(Process::default());
                let live = Live { server: server.clone(), process: process.clone(), cards: Vec::new(), state: State::Running };
                c.mod_host.live.insert(name, live);
                let (core, places) = (core.clone(), places.clone());
                thread::spawn(move || keep(&core, &about, &places, &server, &process));
            }
            Err(e) => _ = c.mod_host.errors.insert(name, e),
        }
    }
    c.repaint();
}

fn command(about: &Manifest, places: &Places, server: &Server) -> io::Result<Command> {
    let (dir, data) = (places.mods.join(&about.name), places.data.join(&about.name));
    fs::create_dir_all(&data)?;
    let mut argv = about.run.clone();
    if argv[0].contains('/') {
        argv[0] = dir.join(&argv[0]).to_string_lossy().into_owned();
    }
    let log = fs::OpenOptions::new().create(true).append(true).mode(0o600).open(places.log(&about.name))?;
    let mut command = termux_command(&argv);
    command
        .envs(crate::wayland::env())
        .env("GOD_API", server.path())
        .env("GOD_MOD", &dir)
        .env("GOD_DATA", &data)
        .current_dir(&dir)
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log);
    Ok(command)
}

/// Держит мод запущенным. Упавший поднимает снова, но падающий сразу — только несколько раз.
fn keep(core: &Shared, about: &Manifest, places: &Places, server: &Arc<Server>, process: &Process) {
    let log = places.log(&about.name);
    _ = fs::File::create(&log);
    let mut falls = 0;
    let state = loop {
        let began = Instant::now();
        let end = command(about, places, server).and_then(|c| process.run(c, server));
        if server.stopped() {
            return;
        }
        let why = match end {
            Ok(status) if status.success() => break State::Done,
            Ok(status) => status.code().map_or_else(|| format!("signal {}", status.signal().unwrap_or(0)), |code| format!("exit {code}")),
            // Такой программы нет или её нельзя запустить, ждать нечего.
            Err(e) => break State::Failed(e.to_string()),
        };
        falls = if began.elapsed() < QUICK { falls + 1 } else { 1 };
        if let Ok(mut log) = fs::OpenOptions::new().append(true).open(&log) {
            _ = writeln!(log, "[{why}]");
        }
        if falls == TRIES {
            break State::Failed(tail(&log));
        }
        thread::sleep(Duration::from_secs(u64::from(falls)));
        if server.stopped() {
            return;
        }
    };
    {
        let mut c = lock(core);
        if let Some(live) = c.mod_host.live.get_mut(&about.name).filter(|l| Arc::ptr_eq(&l.server, server)) {
            (live.state, live.cards) = (state, Vec::new());
        }
        c.repaint();
    }
    server.stop();
}

/// Последние строки журнала: там мод пишет, что ему не понравилось.
fn tail(log: &Path) -> String {
    let text = String::from_utf8_lossy(&fs::read(log).unwrap_or_default()).into_owned();
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let all = lines[lines.len().saturating_sub(6)..].join("\n");
    all.chars().rev().take(600).collect::<Vec<_>>().into_iter().rev().collect()
}

#[cfg(test)]
mod test;
