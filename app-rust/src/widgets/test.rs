//! Виджеты без телефона: команда `widget`, папки и полоска в окне без экрана.
//! С `MACRO_PNG=папка` сохраняет кадры картинками.
use super::*;
use std::process::Command;

/// Папка видов для проверки в окне.
pub(super) static DESIGNS: Mutex<Option<PathBuf>> = Mutex::new(None);

struct Place(PathBuf);
impl Drop for Place {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
impl Place {
    fn new(name: &str) -> Place {
        let dir = std::env::temp_dir().join(format!("god-widgets-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("home")).unwrap();
        Place(dir)
    }
    fn worker(&self) -> Worker {
        Worker::new(self.0.join("usr/var/run/god-widgets"), self.0.join("home/.config/god-termux/widgets")).unwrap()
    }
    fn widget(&self, args: &[&str]) -> (bool, String) {
        let script = Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("../god/runtime/widget");
        let out = Command::new("bash").arg(script).args(args).env("HOME", self.0.join("home")).env("PREFIX", self.0.join("usr")).output().unwrap();
        (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr))
    }
}

fn names(d: &Data) -> Vec<&str> {
    d.items.iter().map(|(n, _)| n.as_str()).collect()
}
fn value(d: &Data, name: &str, key: &str) -> Value {
    d.items.iter().find(|(n, _)| n == name).and_then(|(_, v)| v.get(key)).cloned().unwrap_or_default()
}

/// Команда нужна из Termux: на ПК программ `/system/bin` нет.
#[test]
fn command_drives_the_strip() {
    if !Path::new("/system/bin/env").exists() {
        return;
    }
    let place = Place::new("command");
    let (mut w, mut d) = (place.worker(), Data::default());
    let read = |w: &mut Worker, d: &mut Data| {
        w.read_files();
        w.update(d)
    };
    assert!(read(&mut w, &mut d));
    assert_eq!(names(&d), BUILTIN);
    assert!(!read(&mut w, &mut d), "без изменений полоска не перерисовывается");

    let ok = |args: &[&str]| assert_eq!(place.widget(args), (true, String::new()), "{args:?}");
    ok(&["set", "build", "--text", "73 %", "--progress", "173%", "--color", "red;}", "--rows", "a=1\nb = x=y", "--button", "Стоп=kill 1", "--button", "Ещё=ls"]);
    let mut buf = [0; 512];
    std::thread::sleep(Duration::from_millis(20));
    assert!(w.notify.read(&mut buf).is_ok(), "inotify заметил команду");
    let epoch = d.epoch;
    assert!(read(&mut w, &mut d));
    assert_eq!(names(&d), ["mem", "cpu", "storage", "net", "build", CLOCK], "часы остаются справа");
    assert!(d.epoch > epoch && d.html.contains("w-build"));
    assert_eq!(value(&d, "build", "text"), "73 %".into());
    assert_eq!(value(&d, "build", "progress"), Value::Num(100.0));
    assert_eq!(value(&d, "build", "color"), "var(--accent)".into(), "чужой стиль в разметку не попадает");
    let Value::List(rows) = value(&d, "build", "rows") else { panic!() };
    assert_eq!(rows[1].field("value"), Some(&"x=y".into()));
    let Value::List(buttons) = value(&d, "build", "buttons") else { panic!() };
    assert_eq!((buttons.len(), buttons[0].field("run")), (2, Some(&"kill 1".into())));

    // Меняется одно значение: документ заново не читается.
    let epoch = d.epoch;
    ok(&["set", "build", "--text", "80"]);
    assert!(read(&mut w, &mut d));
    assert_eq!((d.epoch, value(&d, "build", "text")), (epoch, Value::Num(80.0)));
    ok(&["set", "build", "--progress", ""]);
    read(&mut w, &mut d);
    assert_eq!(value(&d, "build", "has_progress"), Value::Bool(false));

    ok(&["open", "build"]);
    assert!(read(&mut w, &mut d));
    assert_eq!(d.ask.take(), Some(Some("build".into())));
    ok(&["close"]);
    read(&mut w, &mut d);
    assert_eq!(d.ask.take(), Some(None));

    ok(&["off", "cpu"]);
    ok(&["off", "net"]);
    ok(&["on", "cpu"]);
    read(&mut w, &mut d);
    assert_eq!(names(&d), ["mem", "cpu", "storage", "build", CLOCK]);
    assert!(d.known.iter().any(|k| k.name == "net" && !k.on), "спрятанный виджет остаётся в настройках");

    assert!(place.widget(&["new", "mine"]).0);
    ok(&["set", "mine", "--text", "5"]);
    read(&mut w, &mut d);
    assert!(d.html.contains("big-number") && d.html.contains("mine/style.css"));
    assert_eq!(place.widget(&["list"]).1, "build\nmine\n");
    ok(&["remove", "build"]);
    read(&mut w, &mut d);
    assert_eq!(names(&d), ["mem", "cpu", "storage", "mine", CLOCK]);

    // Описание для агентов: чужие записи в AGENTS.md остаются на месте, повтор ничего не копит.
    let share = place.0.join("usr/share/god-terminal");
    fs::create_dir_all(&share).unwrap();
    let docs = Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("../god/docs");
    assert!(Command::new("cp").arg("-r").arg(docs.join("ru")).arg(docs.join("en")).arg(&share).status().unwrap().success());
    let project = place.0.join("my project");
    fs::create_dir(&project).unwrap();
    let dir = project.to_str().unwrap();
    assert!(place.widget(&["docs", dir, "--lang", "en"]).0);
    let agents = || fs::read_to_string(project.join("AGENTS.md")).unwrap();
    assert!(agents().contains("where you are working") && project.join("docs/god-terminal/widget-design.md").is_file());
    fs::write(project.join("AGENTS.md"), format!("# Мои правила\n\n{}\nконец\n", agents())).unwrap();
    for _ in 0..2 {
        assert!(place.widget(&["docs", dir, "--lang", "ru"]).0);
    }
    let text = agents();
    assert!(text.starts_with("# Мои правила\n") && text.trim_end().ends_with("конец"), "{text}");
    assert_eq!((text.matches("god-terminal:start").count(), text.matches("где вы работаете").count(), text.matches("where you").count()), (1, 1, 0));
    fs::write(project.join("AGENTS.md"), "только своё\n").unwrap();
    assert!(place.widget(&["docs", dir, "--lang", "ru"]).0 && agents().starts_with("только своё\n\n<!--"));
    assert!(!place.widget(&["docs", "/no/such"]).0 && !place.widget(&["docs", dir, "--lang", "../en"]).0);

    for bad in [&["set", "../x", "--text", "1"][..], &["set", "a", "--text"], &["set", "a", "text", "1"], &["remove", ".."], &["new", "mine"], &["fly"], &[]] {
        assert!(!place.widget(bad).0, "{bad:?}");
    }
    assert!(!place.0.join("usr/var/run/god-widgets/a").exists());
}

#[test]
fn broken_look_does_not_break_the_others() {
    let place = Place::new("broken");
    let mut w = place.worker();
    for (name, text) in [("bad", "</div><b>{{text}}"), ("good", "<b class=\"mine\">{{text}}</b>")] {
        fs::create_dir_all(w.designs.join(name)).unwrap();
        fs::write(w.designs.join(name).join("chip.html"), text).unwrap();
    }
    let mut d = Data::default();
    w.read_files();
    w.update(&mut d);
    assert!(d.html.contains("class=\"mine\"") && d.html.contains("class=\"error\""));
    assert_eq!(check(&d.html[d.html.find("<div class=\"bar\"").unwrap()..d.html.find("</body>").unwrap()]), None);
    // Правка стиля перечитывает документ, хотя разметка та же.
    let epoch = d.epoch;
    fs::write(w.designs.join("good/style.css"), ".w-good b { color: red; }").unwrap();
    w.read_files();
    assert!(w.update(&mut d) && d.epoch > epoch);
}

/// Своя полоска: порядок, вложенные файлы, высота. Ошибка в ней возвращает обычную.
#[test]
fn own_strip_includes_files() {
    if !Path::new("/system/bin/env").exists() {
        return;
    }
    let place = Place::new("panel");
    let mut w = place.worker();
    let mut d = Data::default();
    let mut read = |w: &mut Worker| {
        w.read_files();
        w.update(&mut d);
        (d.html.clone(), d.height)
    };
    let (usual, height) = read(&mut w);
    assert!(height == 28.0 && usual.contains("default.css") && !usual.contains("<include"));
    let at = |html: &str, name: &str| html.find(&format!("id=\"chip-{name}\"")).unwrap_or(usize::MAX);
    assert!(at(&usual, "mem") < at(&usual, "net") && at(&usual, "net") < at(&usual, "clock"));

    let (ok, text) = place.widget(&["panel"]);
    assert!(ok, "{text}");
    let file = w.designs.join("panel.html");
    // Нетронутая копия даёт ту же полоску.
    assert_eq!(read(&mut w).0.trim_end(), usual.trim_end());
    assert!(!place.widget(&["panel"]).0);

    let own = |body: &str| format!("<html><head><link rel=\"stylesheet\" href=\"default.css\"></head><body data-model=\"app\">{body}</body></html>");
    fs::write(&file, own("<!-- <include src=\"net/chip.html\"/> --><include src=\"clock/chip.html\"/><include src=\"sub/logo.html\"></include><include src=\"*/chip.html\"/>")).unwrap();
    fs::create_dir_all(w.designs.join("sub")).unwrap();
    fs::write(w.designs.join("sub/logo.html"), "<b>лого</b><include src=\"mem/chip.html\"/>").unwrap();
    fs::write(w.designs.join("panel.css"), "body { --height: 40px; }").unwrap();
    let (html, height) = read(&mut w);
    assert_eq!(height, 40.0);
    assert!(at(&html, "clock") < at(&html, "mem") && at(&html, "mem") < at(&html, "cpu") && html.contains("лого"), "{html}");
    assert!(["mem", "cpu", "net", "clock"].iter().all(|n| html.matches(&format!("id=\"chip-{n}\"")).count() == 1));

    // Чужие папки, вход в себя и сломанная разметка.
    fs::write(w.designs.join("loop.html"), "<include src=\"loop.html\"/>").unwrap();
    for bad in ["<include src=\"../../secret\"/>", "<include src=\"/etc/hosts\"/>", "<include src=\"loop.html\"/>", "<include src=\"no.html\"/>", "<div>"] {
        fs::write(&file, own(bad)).unwrap();
        let (html, _) = read(&mut w);
        assert!(html.contains("class=\"error\">panel.html:") && at(&html, "clock") != usize::MAX, "{bad}");
    }
    assert!(place.widget(&["panel", "reset"]).0 && !file.exists() && w.designs.join("panel.html.bak").is_file());
    let (html, height) = read(&mut w);
    assert!(html == usual && height == 28.0);
}

#[test]
fn values_keep_their_look() {
    assert_eq!(parse("text", "007"), "007".into());
    assert_eq!(parse("text", "1.50"), "1.50".into());
    assert_eq!(parse("text", "-3"), Value::Num(-3.0));
    assert_eq!(parse("text", "NaN"), "NaN".into());
    assert_eq!(parse("progress", "x"), Value::Null);
    assert_eq!(parse("history", "0 5 10"), Value::list([2.0, 50.0, 100.0]));
    assert!(valid("a-b_1") && !valid("") && !valid(".open") && !valid("-x") && !valid("я"));
}

/// Настоящие замеры этой машины для проверки в окне. Сеть придумана: без Android её счётчиков нет.
/// Снимок один на всё приложение, поэтому такие проверки идут по одной.
pub(crate) struct Filled(Worker, Place, #[allow(dead_code)] std::sync::MutexGuard<'static, ()>);
impl Filled {
    pub fn new() -> Filled {
        static ONE: Mutex<()> = Mutex::new(());
        let one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let place = Place::new("window");
        let mut w = place.worker();
        *lock(&DESIGNS) = Some(w.designs.clone());
        w.meter.speed = Some([1_300_000.0, 21_000.0]);
        w.meter.speed_history = (0..48).map(|i| (i * i % 37) as f32 * 40_000.0).collect();
        let mut f = Filled(w, place, one);
        f.refresh();
        f
    }
    /// То же, что делает поток раз в две секунды.
    pub fn refresh(&mut self) {
        for _ in 0..2 {
            std::thread::sleep(Duration::from_millis(120));
            let open = lock(&OPEN).clone();
            self.0.meter.sample(|n| n != "net", open.as_deref());
        }
        self.0.read_files();
        self.0.update(&mut lock(&DATA));
    }
    pub fn write(&self, name: &str, values: &[(&str, &str)]) {
        let dir = self.0.live.join(name);
        fs::create_dir_all(&dir).unwrap();
        values.iter().for_each(|(k, v)| fs::write(dir.join(k), v).unwrap());
    }
    /// Читает только файлы, без замеров и ожидания.
    pub fn refresh_files(&mut self) {
        self.0.read_files();
        self.0.update(&mut lock(&DATA));
    }
    pub fn remove(&self, name: &str) {
        fs::remove_dir_all(self.0.live.join(name)).unwrap();
    }
    pub fn hide(&self, name: &str) {
        let mut off = names_off(&self.0.designs);
        off.insert(name.into());
        fs::write(self.0.designs.join("off"), off.into_iter().map(|n| n + "\n").collect::<String>()).unwrap();
    }
    pub fn designs(&self) -> &Path {
        &self.0.designs
    }
    pub fn design(&self, file: &str, text: &str) {
        fs::write(self.0.designs.join(file), text).unwrap();
    }
    pub fn ask(&self, name: &str) {
        fs::write(self.0.live.join(".open"), name).unwrap();
    }
}

impl Drop for Filled {
    fn drop(&mut self) {
        *lock(&DESIGNS) = None;
    }
}

/// Примеры из описания для агентов работают, а названные там ключи и команды существуют.
#[test]
fn documents_match_the_app() {
    let root = Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("../god");
    let script = fs::read_to_string(root.join("runtime/widget")).unwrap();
    for lang in ["ru", "en"] {
        let read = |name: &str| fs::read_to_string(root.join("docs").join(lang).join(name)).unwrap();
        let (guide, design) = (read("widgets.md"), read("widget-design.md"));
        let html = design.split("```html\n").nth(1).and_then(|t| t.split("```").next()).unwrap();
        assert_eq!(check(html), None, "{lang}");
        for key in ["label", "text", "progress", "color", "title", "body", "rows", "history", "button", "tap"] {
            assert!(guide.contains(&format!("| `{key}` |")) && script.contains(&format!("--{key} ")), "{lang} {key}");
        }
        for command in ["set", "remove", "open", "close", "off", "on", "list", "new", "panel", "docs"] {
            assert!(guide.contains(&format!("`widget {command}")), "{lang} {command}");
        }
        for file in ["widgets.md", "widget-design.md", "environment.md"] {
            assert!(read("AGENTS.md").contains(&format!("docs/god-terminal/{file}")) && !read(file).is_empty());
        }
    }
}
