//! Замеры для встроенных виджетов. Подробности собираются только для раскрытой карточки.
use super::{bars, storage, Values, CLOCK};
use crate::i18n::{english, tr};
use rakit::expr::Value;
use std::{
    collections::{HashMap, VecDeque},
    fs::{self, File},
    net::Ipv4Addr,
    os::unix::fs::{FileExt, MetadataExt},
    time::{Duration, Instant},
};

pub const HISTORY: usize = 48;
const SHORT: Duration = Duration::from_millis(100);
/// Строк в списке программ.
const TOP: usize = 6;

#[derive(Default)]
pub struct Meter {
    cpu: Option<Cpu>,
    /// Счётчиков простоя нет, больше их не ищем.
    no_cpu: bool,
    load: Vec<f32>,
    load_history: VecDeque<f32>,
    memory: Memory,
    memory_history: VecDeque<f32>,
    net: Option<(Instant, [u64; 2])>,
    /// Байт принято и отдано на момент запуска.
    net_start: Option<[u64; 2]>,
    pub(super) speed: Option<[f32; 2]>,
    pub(super) speed_history: VecDeque<f32>,
    /// Байт свободно и всего.
    disk: Option<[u64; 2]>,
    now: Option<Moment>,
    open: Option<String>,
    ticks: Option<(Instant, HashMap<i32, u64>)>,
    /// Нагрузка программ известна: прошло два замера.
    measured: bool,
    /// Само приложение и программы терминала, самые тяжёлые впереди.
    own: Program,
    programs: Vec<Program>,
    /// Карточку только что открыли, следующий замер нужен скорее.
    hurry: bool,
}

/// КБ из `/proc/meminfo`.
#[derive(Default)]
struct Memory {
    total: u64,
    available: u64,
    free: u64,
    /// Файлы, которые телефон держит под рукой и при нужде выбросит.
    cache: u64,
    /// Память всех программ телефона.
    anon: u64,
    swap: [u64; 2],
}

/// Программы с одинаковым именем считаются вместе.
#[derive(Clone, Default)]
struct Program {
    name: String,
    count: usize,
    /// Проценты всего процессора.
    load: f32,
    /// КБ, которые заняты самой программой, без общих библиотек.
    memory: u64,
}

impl Meter {
    /// Полоску не показывали: разница с прошлым замером ничего не значит.
    pub fn rest(&mut self) {
        self.cpu = None;
        self.net = None;
        self.ticks = None;
    }

    /// `true`, если скоро нужен следующий замер.
    pub fn sample(&mut self, on: impl Fn(&str) -> bool, open: Option<&str>) -> bool {
        let (mem, cpu, net) = (on("mem"), on("cpu"), on("net"));
        if mem {
            self.memory = meminfo(&fs::read_to_string("/proc/meminfo").unwrap_or_default());
            let used = self.memory.used();
            push(&mut self.memory_history, used);
        }
        if cpu && !self.no_cpu {
            match &mut self.cpu {
                // Карточку открыли сразу после замера: за доли секунды нагрузку не узнать.
                Some(c) if c.at.elapsed() < SHORT => {}
                Some(c) => {
                    self.load = c.sample();
                    let all = average(&self.load);
                    push(&mut self.load_history, all);
                }
                None => {
                    self.cpu = Cpu::new();
                    self.no_cpu = self.cpu.is_none();
                }
            }
        }
        if net {
            self.network();
        }
        self.disk = on("storage").then(|| disk(&crate::paths::paths().home)).flatten();
        self.now = on(CLOCK).then(Moment::now).flatten();
        self.hurry = open != self.open.as_deref();
        if self.hurry {
            self.open = open.map(str::to_string);
            self.programs.clear();
        }
        let programs = matches!(open, Some("mem" | "cpu"));
        if programs {
            self.programs();
        } else {
            self.ticks = None;
            self.measured = false;
        }
        mem || cpu || net || programs
    }

    fn network(&mut self) {
        let Some(all) = crate::android::traffic() else { return };
        let now = Instant::now();
        self.net_start.get_or_insert(all);
        if self.net.is_some_and(|(at, _)| now.duration_since(at) < SHORT) {
            return;
        }
        if let Some((at, old)) = self.net.replace((now, all)) {
            let time = now.duration_since(at).as_secs_f32().max(0.1);
            let speed = [0, 1].map(|i| all[i].saturating_sub(old[i]) as f32 / time);
            self.speed = Some(speed);
            push(&mut self.speed_history, speed[0] + speed[1]);
        }
    }

    pub fn hurry(&self) -> bool {
        self.hurry
    }

    /// Программы терминала. Чужие процессы Android не показывает.
    fn programs(&mut self) {
        // SAFETY: обе функции только возвращают числа.
        let (me, tick) = unsafe { (libc::getuid(), libc::sysconf(libc::_SC_CLK_TCK) as f32) };
        let now = Instant::now();
        let cores = self.load.len().max(1) as f32;
        let mut ticks = HashMap::new();
        let mut all: HashMap<String, Program> = HashMap::new();
        for e in fs::read_dir("/proc").into_iter().flatten().flatten() {
            let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<i32>().ok()) else { continue };
            if !e.metadata().is_ok_and(|m| m.uid() == me) {
                continue;
            }
            let read = |name: &str| fs::read(e.path().join(name)).ok();
            let Some(used) = read("stat").and_then(|t| stat(&String::from_utf8_lossy(&t))) else { continue };
            ticks.insert(pid, used);
            let load = self.ticks.as_ref().and_then(|(at, old)| {
                Some(used.saturating_sub(*old.get(&pid)?) as f32 / tick / now.duration_since(*at).as_secs_f32().max(0.1) * 100.0 / cores)
            });
            let memory = read("status").map_or(0, |t| kb(&String::from_utf8_lossy(&t), "RssAnon:"));
            let one = Program { name: String::new(), count: 1, load: load.unwrap_or(0.0), memory };
            if pid == std::process::id() as i32 {
                self.own = one;
                continue;
            }
            // У завершённых процессов командной строки уже нет.
            let Some(name) = read("cmdline").and_then(|c| label(&c)) else { continue };
            let p = all.entry(name).or_default();
            p.count += 1;
            p.load += one.load;
            p.memory += one.memory;
        }
        self.measured = self.ticks.replace((now, ticks)).is_some();
        self.programs = all.into_iter().map(|(name, p)| Program { name, ..p }).collect();
        if self.open.as_deref() == Some("mem") {
            self.programs.sort_by(|a, b| b.memory.cmp(&a.memory).then_with(|| a.name.cmp(&b.name)));
        } else {
            self.programs.sort_by(|a, b| b.load.total_cmp(&a.load).then_with(|| a.name.cmp(&b.name)));
        }
    }

    fn memory_card(&self, put: &mut impl FnMut(&str, Value)) {
        let m = &self.memory;
        let programs: u64 = self.programs.iter().map(|p| p.memory).sum();
        let terminal = (self.own.memory + programs).min(m.anon);
        let system = m.total.saturating_sub(m.free + m.cache + m.anon);
        let show = |kb: u64| size(kb * 1024);
        put("value", trf!("{} из {}", "{} of {}", show(m.total.saturating_sub(m.available)), show(m.total)).into());
        put("history", bars(self.memory_history.iter(), 100.0));
        let part = |name: &str, hint: &str, kb: u64, color: &str| part(name, hint, show(kb), kb as f32 / m.total as f32 * 100.0, color);
        put("parts", Value::list([
            part(tr("Терминал", "Terminal"), tr("God Terminal и запущенные в нём программы", "God Terminal and the programs running in it"), terminal, OURS),
            part(tr("Android и приложения", "Android and apps"), tr("всё остальное, что открыто на телефоне", "everything else that is open on the phone"), m.anon - terminal, OTHERS),
            part(tr("Система и драйверы", "System and drivers"), tr("ядро, экран, видеокарта, сжатая подкачка", "kernel, screen, GPU, compressed swap"), system, SYSTEM),
            part(tr("Кэш файлов", "File cache"), tr("освободится сам, когда понадобится место", "is freed when the space is needed"), m.cache, CACHE),
            part(tr("Свободно", "Free"), "", m.free, FREE),
        ]));
        let mut rows = vec![heading(tr("Программы терминала", "Programs in the terminal"), "")];
        rows.push(row("God Terminal", show(self.own.memory)));
        rows.extend(self.programs.iter().take(TOP).map(|p| row(&p.title(), show(p.memory))));
        if let Some(rest) = rest(&self.programs) {
            rows.push(row(&rest, show(self.programs.iter().skip(TOP).map(|p| p.memory).sum())));
        }
        rows.push(heading(tr("Ещё", "More"), ""));
        rows.push(row(tr("Подкачка", "Swap"), trf!("{} из {}", "{} of {}", show(m.swap[0].saturating_sub(m.swap[1])), show(m.swap[0]))));
        put("rows", Value::list(rows));
    }

    fn disk_card(&self, [free, total]: [u64; 2], put: &mut impl FnMut(&str, Value)) {
        put("value", trf!("{} из {}", "{} of {}", size(total - free), size(total)).into());
        let part = |name: &str, hint: &str, bytes: u64, color: &str| part(name, hint, size(bytes), bytes as f32 / total as f32 * 100.0, color);
        let Some(usage) = storage::usage(super::wake) else {
            put("parts", Value::list([part(tr("Занято", "Used"), "", total - free, OTHERS), part(tr("Свободно", "Free"), "", free, FREE)]));
            return put("rows", Value::list([row(tr("Считаю, сколько занимает терминал…", "Measuring the terminal…"), "")]));
        };
        let ours = usage.total().min(total - free);
        put("parts", Value::list([
            part(tr("Терминал", "Terminal"), tr("God Terminal со всем, что в нём установлено", "God Terminal and everything installed in it"), ours, OURS),
            part(tr("Остальное", "Everything else"), tr("Android, приложения, фото и другие файлы", "Android, apps, photos and other files"), total - free - ours, OTHERS),
            part(tr("Свободно", "Free"), "", free, FREE),
        ]));
        let mut all = [
            ("Arch Linux", usage.arch),
            (tr("Домашняя папка", "Home folder"), usage.home),
            (tr("Termux и его пакеты", "Termux and its packages"), usage.termux),
            (tr("Кэш и временные файлы", "Cache and temporary files"), usage.cache),
            (tr("Само приложение", "The app itself"), usage.app),
        ];
        all.sort_by_key(|p| std::cmp::Reverse(p.1));
        let mut rows = vec![heading(tr("Среда терминала", "Terminal environment"), &size(usage.total()))];
        rows.extend(all.iter().filter(|p| p.1 > 0).map(|(name, bytes)| row(name, size(*bytes))));
        put("rows", Value::list(rows));
    }

    fn cpu_card(&self, all: f32, put: &mut impl FnMut(&str, Value)) {
        put("history", bars(self.load_history.iter(), 100.0));
        let core = |(i, load): (usize, &f32)| Value::map([("name", Value::Num(i as f64 + 1.0)), ("load", Value::Num(load.round() as f64))]);
        put("cores", Value::list(self.load.iter().enumerate().map(core)));
        let percent = |v: f32| if v > 0.0 && v < 0.95 { format!("{} %", number(v as f64, 1)) } else { format!("{v:.0} %") };
        let mut rows = vec![];
        if self.measured {
            // Замеры сделаны не в один миг, поэтому сумма может чуть превысить общую загрузку.
            let own = self.own.load.min(all);
            let programs = self.programs.iter().map(|p| p.load).sum::<f32>().min(all - own);
            let part = |name: &str, hint: &str, load: f32, color: &str| part(name, hint, percent(load), load, color);
            put("parts", Value::list([
                part(tr("Программы терминала", "Programs in the terminal"), tr("всё, что запущено во вкладках", "everything running in the tabs"), programs, OURS),
                part("God Terminal", tr("само приложение: рисует экран и эту карточку", "the app itself: draws the screen and this card"), own, OWN),
                part(tr("Android и приложения", "Android and apps"), tr("система и всё остальное на телефоне", "the system and everything else on the phone"), all - own - programs, OTHERS),
                part(tr("Простаивает", "Idle"), "", 100.0 - all, FREE),
            ]));
            rows.push(heading(tr("Программы терминала", "Programs in the terminal"), ""));
            let busy: Vec<_> = self.programs.iter().filter(|p| p.load >= 0.05).take(TOP).collect();
            if busy.is_empty() {
                rows.push(row(tr("Все ждут, процессор не занимают", "All are waiting, no load"), ""));
            }
            rows.extend(busy.iter().map(|p| row(&p.title(), percent(p.load))));
        } else {
            rows.push(row(tr("Смотрю, кто занимает процессор…", "Checking what uses the processor…"), ""));
        }
        rows.push(heading(tr("Ещё", "More"), ""));
        if let Some((low, high)) = frequency(self.load.len()) {
            rows.push(row(tr("Частота ядер", "Core frequency"), if low == high { ghz(low) } else { trf!("{} – {}", "{} – {}", ghz(low), ghz(high)) }));
        }
        if let Some(load) = queue() {
            rows.push(row(tr("Очередь за 1, 5 и 15 минут", "Load over 1, 5 and 15 minutes"), load.map(|v| number(v, 1)).join(" · ")));
        }
        put("rows", Value::list(rows));
    }

    /// Что показывает встроенный виджет. У остальных своих значений нет.
    pub fn values(&self, name: &str) -> Values {
        let mut v = Values::new();
        let mut put = |key: &str, value: Value| drop(v.insert(key.into(), value));
        let open = self.open.as_deref() == Some(name);
        match name {
            "mem" => {
                put("label", "RAM".into());
                if self.memory.total == 0 {
                    put("text", "—".into());
                    return v;
                }
                let used = self.memory.used();
                put("text", format!("{used:.0} %").into());
                put("progress", Value::Num(used.round() as f64));
                put("color", level(used, 85.0, 93.0));
                if open {
                    self.memory_card(&mut put);
                }
            }
            "cpu" => {
                put("label", "CPU".into());
                if self.load.is_empty() {
                    put("text", "—".into());
                    return v;
                }
                let all = average(&self.load);
                put("text", format!("{all:.0} %").into());
                put("progress", (all.round() as f64).into());
                put("color", level(all, 75.0, 92.0));
                if open {
                    self.cpu_card(all, &mut put);
                }
            }
            "storage" => {
                put("label", "ROM".into());
                let Some([free, total]) = self.disk.filter(|d| d[1] > 0) else {
                    put("text", "—".into());
                    return v;
                };
                let used = (total - free) as f32 / total as f32 * 100.0;
                put("text", format!("{used:.0} %").into());
                put("progress", Value::Num(used.round() as f64));
                put("color", level(used, 90.0, 96.0));
                if open {
                    self.disk_card([free, total], &mut put);
                }
            }
            "net" => {
                put("label", "".into());
                let Some([down, up]) = self.speed else {
                    put("text", "↓ — ↑ —".into());
                    return v;
                };
                put("text", format!("↓ {} ↑ {}", short(down), short(up)).into());
                if open {
                    put("value", "".into());
                    put("history", bars(self.speed_history.iter(), 10_000.0));
                    let mut rows = vec![row(tr("Приём", "Download"), speed(down)), row(tr("Отдача", "Upload"), speed(up))];
                    let peak = self.speed_history.iter().copied().fold(0.0, f32::max);
                    rows.push(row(tr("Наибольшая за полторы минуты", "Highest in a minute and a half"), speed(peak)));
                    if let (Some(start), Some((_, now))) = (self.net_start, self.net) {
                        let all = [0, 1].map(|i| size(now[i].saturating_sub(start[i])));
                        rows.push(group(tr("Принято с запуска", "Received since start"), all[0].clone()));
                        rows.push(row(tr("Отдано с запуска", "Sent since start"), all[1].clone()));
                    }
                    let mut first = true;
                    for (name, ip) in addresses() {
                        let make = if std::mem::take(&mut first) { group } else { row };
                        rows.push(make(&trf!("Адрес {name}", "Address {name}"), ip.to_string()));
                    }
                    put("rows", Value::list(rows));
                }
            }
            CLOCK => {
                put("label", "".into());
                let Some(now) = &self.now else { return v };
                put("text", format!("{:02}:{:02}", now.hour, now.minute).into());
                if open {
                    put("heading", now.date().into());
                    put("days", now.month_days());
                    // SAFETY: функция заполняет структуру целиком или возвращает ошибку.
                    let up = unsafe {
                        let mut t: libc::timespec = std::mem::zeroed();
                        (libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut t) == 0).then_some(t.tv_sec as u64 / 60)
                    };
                    if let Some(m) = up {
                        let text = trf!("{} д {} ч {} мин", "{} d {} h {} min", m / 1440, m / 60 % 24, m % 60);
                        put("rows", Value::list([group(tr("Телефон включён", "Phone is on for"), text)]));
                    }
                }
            }
            _ => {}
        }
        v
    }
}

fn push(history: &mut VecDeque<f32>, value: f32) {
    // Пустое начало: график сразу во всю ширину, новые столбики входят справа.
    if history.len() < HISTORY {
        history.resize(HISTORY, 0.0);
    }
    history.pop_front();
    history.push_back(value);
}

fn row(name: &str, value: impl Into<Value>) -> Value {
    Value::map([("name", Value::from(name)), ("value", value.into())])
}
/// Строка, перед которой проведена черта.
fn group(name: &str, value: impl Into<Value>) -> Value {
    Value::map([("name", Value::from(name)), ("value", value.into()), ("group", true.into())])
}

/// Цвет полоски: обычный, жёлтый или красный.
fn level(value: f32, warn: f32, bad: f32) -> Value {
    match value {
        v if v >= bad => "#e5484d".into(),
        v if v >= warn => "#e0a030".into(),
        _ => "".into(),
    }
}

fn average(all: &[f32]) -> f32 {
    all.iter().sum::<f32>() / all.len().max(1) as f32
}

/// Загрузка ядер по счётчикам простоя: `/proc/stat` Android приложениям не даёт.
struct Cpu {
    cores: Vec<Vec<File>>,
    at: Instant,
    idle: Vec<u64>,
}

impl Cpu {
    fn new() -> Option<Cpu> {
        let core = |n: usize| {
            let states = (0..16).map_while(|s| File::open(format!("/sys/devices/system/cpu/cpu{n}/cpuidle/state{s}/time")).ok());
            Some(states.collect::<Vec<_>>()).filter(|s| !s.is_empty())
        };
        let cores: Vec<_> = (0..64).map_while(core).collect();
        if cores.is_empty() {
            return None;
        }
        let mut cpu = Cpu { cores, at: Instant::now(), idle: vec![] };
        cpu.idle = cpu.read();
        Some(cpu)
    }
    /// Микросекунды простоя каждого ядра.
    fn read(&self) -> Vec<u64> {
        let one = |f: &File| {
            let mut buf = [0; 24];
            let n = f.read_at(&mut buf, 0).ok()?;
            std::str::from_utf8(&buf[..n]).ok()?.trim().parse::<u64>().ok()
        };
        self.cores.iter().map(|states| states.iter().filter_map(one).sum()).collect()
    }
    fn sample(&mut self) -> Vec<f32> {
        let (now, idle) = (Instant::now(), self.read());
        let time = now.duration_since(self.at).as_micros().max(1) as f32;
        let load = idle.iter().zip(&self.idle).map(|(new, old)| (100.0 - new.saturating_sub(*old) as f32 / time * 100.0).clamp(0.0, 100.0));
        let load = load.collect();
        (self.at, self.idle) = (now, idle);
        load
    }
}

const OURS: &str = "var(--accent)";
const OWN: &str = "#30a46c";
const OTHERS: &str = "#a78bda";
const SYSTEM: &str = "#e0a030";
const CACHE: &str = "var(--soft)";
const FREE: &str = "var(--line)";

/// Кусок цветной полосы и строка под ней: на что ушло.
fn part(name: &str, hint: &str, value: String, percent: f32, color: &str) -> Value {
    Value::map([
        ("name", Value::from(name)),
        ("hint", hint.into()),
        ("value", value.into()),
        ("size", Value::Num((percent.max(0.0) * 10.0).round() as f64)),
        ("color", color.into()),
    ])
}
fn heading(name: &str, value: &str) -> Value {
    Value::map([("name", Value::from(name)), ("value", value.into()), ("group", true.into()), ("head", true.into())])
}

impl Program {
    fn title(&self) -> String {
        if self.count > 1 { format!("{} ×{}", self.name, self.count) } else { self.name.clone() }
    }
}
/// «Ещё 12 программ» под коротким списком.
fn rest(all: &[Program]) -> Option<String> {
    let more: usize = all.iter().skip(TOP).map(|p| p.count).sum();
    (more > 0).then(|| trf!("Остальные, {more}", "Others, {more}"))
}

/// Имя для списка. Одно «python» ничего не говорит, поэтому рядом стоит его скрипт.
fn label(cmdline: &[u8]) -> Option<String> {
    let name = crate::session::program(cmdline)?;
    let version = |s: &str| s.chars().all(|c| c.is_ascii_digit() || c == '.');
    if version(&name) {
        // «claude/versions/2.1.354»: файл назван номером, имя программы стоит выше.
        let path = cmdline.split(|&b| b == 0).filter_map(|a| std::str::from_utf8(a).ok()).find(|a| a.ends_with(&format!("/{name}")));
        let owner = path.and_then(|p| p.rsplit('/').find(|s| !s.is_empty() && !version(s) && !["versions", "bin"].contains(s)));
        return Some(owner.map_or(name.clone(), str::to_string));
    }
    let runner = ["python", "node", "bash", "sh", "perl", "ruby", "java", "bun", "deno"].iter().any(|r| name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.') == *r);
    if !runner {
        return Some(name);
    }
    let base = |path: &str| path.rsplit('/').next().unwrap_or(path).to_string();
    let args = cmdline.split(|&b| b == 0).filter_map(|a| std::str::from_utf8(a).ok()).map(str::to_string).collect::<Vec<_>>();
    // Загрузчик Arch стоит в начале строки, аргументы самой программы идут после её имени.
    let at = args.iter().rposition(|a| base(a).trim_start_matches('-') == name && (a.contains('/') || args[0] == *a))?;
    let script = args[at + 1..].iter().find(|a| !a.is_empty()).filter(|a| !a.starts_with('-')).map(|a| base(a));
    let text = script.map_or(name.clone(), |s| format!("{name} {s}"));
    Some(text.chars().take(40).collect())
}

impl Memory {
    /// Занято, процентов.
    fn used(&self) -> f32 {
        self.total.saturating_sub(self.available) as f32 / self.total.max(1) as f32 * 100.0
    }
}

fn kb(text: &str, key: &str) -> u64 {
    text.lines().find_map(|l| l.strip_prefix(key)?.split_whitespace().next()?.parse().ok()).unwrap_or(0)
}

fn meminfo(text: &str) -> Memory {
    let kb = |key: &str| kb(text, key);
    Memory {
        total: kb("MemTotal:"),
        available: kb("MemAvailable:"),
        free: kb("MemFree:"),
        cache: kb("Cached:") + kb("Buffers:") + kb("SReclaimable:"),
        anon: kb("AnonPages:"),
        swap: [kb("SwapTotal:"), kb("SwapFree:")],
    }
}

/// Такты процессора из `/proc/PID/stat`. Имя в скобках бывает с пробелами.
fn stat(text: &str) -> Option<u64> {
    let mut fields = text.rsplit_once(')')?.1.split_whitespace().skip(11).map(|n| n.parse::<u64>().ok());
    Some(fields.next()?? + fields.next()??)
}

/// Самая низкая и самая высокая частота ядер сейчас, МГц.
fn frequency(cores: usize) -> Option<(u64, u64)> {
    let one = |n| fs::read_to_string(format!("/sys/devices/system/cpu/cpu{n}/cpufreq/scaling_cur_freq")).ok()?.trim().parse::<u64>().ok();
    let all: Vec<u64> = (0..cores).filter_map(one).map(|khz| khz / 1000).collect();
    Some((*all.iter().min()?, *all.iter().max()?))
}
fn ghz(mhz: u64) -> String {
    format!("{} {}", number(mhz as f64 / 1000.0, 1), tr("ГГц", "GHz"))
}

/// Сколько задач в среднем ждёт процессор.
fn queue() -> Option<[f64; 3]> {
    // SAFETY: функция заполняет структуру целиком или возвращает ошибку.
    let info = unsafe {
        let mut info: libc::sysinfo = std::mem::zeroed();
        (libc::sysinfo(&mut info) == 0).then_some(info)?
    };
    Some([0, 1, 2].map(|i| info.loads[i] as f64 / 65536.0))
}

/// Байт свободно и всего там, где лежит папка.
fn disk(dir: &str) -> Option<[u64; 2]> {
    let path = std::ffi::CString::new(dir).ok()?;
    // SAFETY: строка живёт до конца вызова, структура заполняется целиком или возвращается ошибка.
    let s = unsafe {
        let mut s: libc::statvfs = std::mem::zeroed();
        (libc::statvfs(path.as_ptr(), &mut s) == 0).then_some(s)?
    };
    #[allow(clippy::unnecessary_cast)] // ширина полей зависит от процессора
    Some([s.f_bavail as u64 * s.f_frsize as u64, s.f_blocks as u64 * s.f_frsize as u64])
}

/// Адреса телефона в сетях, кроме него самого.
fn addresses() -> Vec<(String, Ipv4Addr)> {
    let mut all = Vec::new();
    // SAFETY: список принадлежит нам до `freeifaddrs`, адрес читается, только если он IPv4.
    unsafe {
        let mut list = std::ptr::null_mut();
        if libc::getifaddrs(&mut list) != 0 {
            return all;
        }
        let mut at = list;
        while let Some(a) = at.as_ref() {
            at = a.ifa_next;
            if a.ifa_addr.is_null() || (*a.ifa_addr).sa_family as i32 != libc::AF_INET {
                continue;
            }
            let ip = Ipv4Addr::from(u32::from_be((*(a.ifa_addr as *const libc::sockaddr_in)).sin_addr.s_addr));
            if !ip.is_loopback() {
                all.push((std::ffi::CStr::from_ptr(a.ifa_name).to_string_lossy().into_owned(), ip));
            }
        }
        libc::freeifaddrs(list);
    }
    all.truncate(4);
    all
}

fn number(value: f64, digits: usize) -> String {
    let text = format!("{value:.digits$}");
    if english() { text } else { text.replace('.', ",") }
}

/// «1,2 ГБ». До сотни виден один знак после запятой.
fn size(bytes: u64) -> String {
    scaled(bytes as f64, [tr("Б", "B"), tr("КБ", "KB"), tr("МБ", "MB"), tr("ГБ", "GB"), tr("ТБ", "TB")])
}
fn speed(bytes: f32) -> String {
    scaled(bytes as f64, [tr("Б/с", "B/s"), tr("КБ/с", "KB/s"), tr("МБ/с", "MB/s"), tr("ГБ/с", "GB/s"), tr("ТБ/с", "TB/s")])
}
/// Для полоски: «35К», «1,2М».
fn short(bytes: f32) -> String {
    match bytes as f64 {
        b if b < 1000.0 => "0".into(),
        b if b < 1000.0 * 1024.0 => format!("{:.0}{}", b / 1024.0, tr("К", "K")),
        b => format!("{}{}", number(b / 1048576.0, (b < 10.0 * 1048576.0) as usize), tr("М", "M")),
    }
}
fn scaled(mut value: f64, units: [&str; 5]) -> String {
    let mut unit = 0;
    while value >= 1000.0 && unit + 1 < units.len() {
        value /= 1024.0;
        unit += 1;
    }
    format!("{} {}", number(value, (unit > 1 && value < 100.0) as usize), units[unit])
}

/// Местное время.
#[derive(Clone, Copy)]
struct Moment {
    year: i32,
    month: usize,
    day: i32,
    /// Понедельник — 0.
    weekday: usize,
    hour: i32,
    minute: i32,
}

impl Moment {
    fn now() -> Option<Moment> {
        // SAFETY: структура заполняется целиком, если ответ не пустой.
        let t = unsafe {
            let (now, mut t) = (libc::time(std::ptr::null_mut()), std::mem::zeroed::<libc::tm>());
            if libc::localtime_r(&now, &mut t).is_null() {
                return None;
            }
            t
        };
        Some(Moment { year: t.tm_year + 1900, month: t.tm_mon as usize, day: t.tm_mday, weekday: (t.tm_wday as usize + 6) % 7, hour: t.tm_hour, minute: t.tm_min })
    }
    fn date(&self) -> String {
        const RU: ([&str; 7], [&str; 12]) = (
            ["Понедельник", "Вторник", "Среда", "Четверг", "Пятница", "Суббота", "Воскресенье"],
            ["января", "февраля", "марта", "апреля", "мая", "июня", "июля", "августа", "сентября", "октября", "ноября", "декабря"],
        );
        const EN: ([&str; 7], [&str; 12]) = (
            ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"],
            ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"],
        );
        let (days, months) = if english() { EN } else { RU };
        format!("{}, {} {}", days[self.weekday], self.day, months[self.month])
    }
    /// Месяц сеткой по семь: названия дней, пустые места, числа.
    fn month_days(&self) -> Value {
        let leap = self.year % 4 == 0 && (self.year % 100 != 0 || self.year % 400 == 0);
        let length = [31, if leap { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][self.month];
        let names = if english() { ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"] } else { ["Пн", "Вт", "Ср", "Чт", "Пт", "Сб", "Вс"] };
        let first = (self.weekday as i32 - (self.day - 1)).rem_euclid(7);
        let cell = |text: Value, sub: bool, now: bool| Value::map([("text", text), ("sub", sub.into()), ("now", now.into())]);
        let mut all: Vec<Value> = names.iter().map(|n| cell((*n).into(), true, false)).collect();
        all.extend((0..first).map(|_| cell(" ".into(), false, false)));
        all.extend((1..=length).map(|d| cell(Value::Num(d as f64), false, d == self.day)));
        Value::list(all)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_short_and_localized() {
        assert_eq!([size(0), size(999), size(5_400_000_000)], ["0 Б", "999 Б", "5,0 ГБ"]);
        assert_eq!([size(1000), size(300 << 20)], ["1 КБ", "300 МБ"]);
        assert_eq!([short(500.0), short(35.0 * 1024.0), short(1.25 * 1048576.0), short(42.0 * 1048576.0)], ["0", "35К", "1,2М", "42М"]);
        crate::i18n::set(crate::i18n::Lang::En);
        assert_eq!([size(5_400_000_000), speed(2048.0)], ["5.0 GB", "2 KB/s"]);
        crate::i18n::set(crate::i18n::Lang::Ru);
    }

    #[test]
    fn system_files_are_read() {
        let m = meminfo("MemTotal: 100 kB\nMemFree: 5 kB\nMemAvailable: 40 kB\nBuffers: 1 kB\nCached: 30 kB\nSwapCached: 9 kB\nSReclaimable: 4 kB\nAnonPages: 33 kB\nSwapTotal: 7 kB\nSwapFree: 3 kB\n");
        assert_eq!((m.used().round(), m.free, m.cache, m.anon, m.swap), (60.0, 5, 35, 33, [7, 3]));
        assert_eq!(stat("5 (a b) c) S 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21"), Some(23));
        assert_eq!(stat("5 (a) S 1"), None);
        assert!(meminfo(&fs::read_to_string("/proc/meminfo").unwrap()).total > 100_000);
        assert!(disk("/").is_some_and(|[free, all]| all > 0 && free <= all));
    }

    #[test]
    fn programs_have_telling_names() {
        let name = |args: &[&str]| label(args.join("\0").as_bytes());
        assert_eq!(name(&["/usr/bin/python3.12", "/home/me/train.py", "--fast"]).as_deref(), Some("python3.12 train.py"));
        assert_eq!(name(&["/usr/lib/ld-linux-aarch64.so.1", "--library-path", "/a", "/usr/bin/node", "server.js"]).as_deref(), Some("node server.js"));
        assert_eq!(name(&["-bash"]).as_deref(), Some("bash"));
        assert_eq!(name(&["bash", "-c", "secret"]).as_deref(), Some("bash"));
        assert_eq!(name(&["/a/ld-linux-aarch64.so.1", "--library-path", "/b", "/home/me/claude/versions/2.1.354", "-c"]).as_deref(), Some("claude"));
        assert_eq!(name(&["2.1"]).as_deref(), Some("2.1"));
        assert_eq!(name(&["vim", "a.txt"]).as_deref(), Some("vim"));
    }

    /// Полоса «на что ушло» складывается в целое, а сама проверка видит себя в списке.
    #[test]
    fn cards_explain_where_everything_goes() {
        let mut m = Meter::default();
        for name in ["mem", "cpu"] {
            for _ in 0..3 {
                m.sample(|n| n != "net", Some(name));
                std::thread::sleep(Duration::from_millis(130));
            }
            assert!(m.own.memory > 1000 && m.measured);
            let v = m.values(name);
            if name == "cpu" && m.no_cpu {
                continue;
            }
            let Some(Value::List(parts)) = v.get("parts") else { panic!("{name}") };
            let sum: f64 = parts.iter().map(|p| p.field("size").unwrap().as_f64().unwrap()).sum();
            assert!((985.0..=1015.0).contains(&sum), "{name} {sum}");
        }
        assert!(!m.sample(|_| false, None) && m.ticks.is_none());
    }

    #[test]
    fn calendar_starts_on_the_right_weekday() {
        // 26 декабря 2026 года — суббота, 1 декабря — вторник.
        let m = Moment { year: 2026, month: 11, day: 26, weekday: 5, hour: 1, minute: 2 };
        assert_eq!(m.date(), "Суббота, 26 декабря");
        let Value::List(days) = m.month_days() else { panic!() };
        assert_eq!(days.len(), 7 + 1 + 31);
        assert_eq!(days[8].field("text"), Some(&Value::Num(1.0)));
        assert_eq!(days.iter().filter(|d| d.field("now") == Some(&Value::Bool(true))).count(), 1);
        assert_eq!(days[7 + 26].field("now"), Some(&Value::Bool(true)));
        let feb = Moment { year: 2028, month: 1, day: 29, weekday: 1, hour: 0, minute: 0 };
        let Value::List(days) = feb.month_days() else { panic!() };
        assert_eq!(days.last().unwrap().field("text"), Some(&Value::Num(29.0)));
    }
}
