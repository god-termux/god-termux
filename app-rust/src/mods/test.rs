//! Установка и запуск модов в своей временной папке.
use super::*;
use crate::{session::SessionManager, split::{PaneManager, SplitRect}, split_test::test_core};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

/// У каждого теста свои папки: настоящие моды телефона не трогаются.
pub fn places() -> Places {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let root = std::env::temp_dir().join(format!("god-mods-{}-{}", std::process::id(), NEXT.fetch_add(1, Relaxed)));
    Places { mods: root.join("mods"), data: root.join("data"), run: root.join("run") }
}

fn core() -> (Shared, Places) {
    let core = test_core(SessionManager::new(), PaneManager::new(1), Arc::new(Mutex::new(SplitRect::new(0., 0., 1., 1.))));
    let places = lock(&core).mod_host.places.clone();
    fs::create_dir_all(&places.mods).unwrap();
    fs::create_dir_all(&places.run).unwrap();
    (core, places)
}

/// Мод из одного скрипта для оболочки Android.
fn script(places: &Places, name: &str, text: &str) {
    let dir = places.mods.join(name);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("main.sh"), text).unwrap();
    fs::write(dir.join("mod.json"), format!(r#"{{"name": "{name}", "version": 1, "run": ["/system/bin/sh", "main.sh"]}}"#)).unwrap();
}

fn soon(what: &str, mut ready: impl FnMut() -> bool) {
    for _ in 0..1000 {
        if ready() {
            return;
        }
        thread::sleep(Duration::from_millis(10));
    }
    panic!("{what}");
}

fn state(core: &Shared, name: &str) -> State {
    let c = lock(core);
    c.mod_host.live.get(name).map(|l| l.state.clone()).unwrap_or_default()
}

/// Запись `tar`: имя, права, вид и содержимое.
fn entry(name: &str, mode: u32, kind: u8, body: &[u8]) -> Vec<u8> {
    let mut h = vec![0u8; 512];
    h[..name.len()].copy_from_slice(name.as_bytes());
    h[100..107].copy_from_slice(format!("{mode:07o}").as_bytes());
    h[124..135].copy_from_slice(format!("{:011o}", body.len()).as_bytes());
    h[156] = kind;
    h.extend_from_slice(body);
    h.resize(h.len().next_multiple_of(512), 0);
    h
}

fn pack(entries: &[Vec<u8>]) -> Vec<u8> {
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    entries.iter().for_each(|e| gz.write_all(e).unwrap());
    gz.write_all(&[0; 1024]).unwrap();
    gz.finish().unwrap()
}

fn offer(raw: &[u8], version: u64) -> Offer {
    let sum: String = Sha256::digest(raw).iter().map(|b| format!("{b:02x}")).collect();
    let all = format!(r#"{{"format": 2, "mods": [{{"name": "one", "version": {version}, "files": {{"any": {{"url": "v2/one.tar.gz", "size": {}, "sha256": "{sum}"}}}}}}]}}"#, raw.len());
    parse(all.as_bytes(), OURS).unwrap().remove(0)
}

const JSON: &[u8] = br#"{"name": "one", "version": 2, "run": ["bin/one"]}"#;

#[test]
fn nothing_runs_until_it_is_turned_on() {
    let (core, places) = core();
    script(&places, "one", "echo started >\"$GOD_DATA/out\"");
    assert!(crate::state::Ui::default().mods.is_empty());
    start(&core);
    assert!(lock(&core).mod_host.live.is_empty() && !places.data.exists());
}

#[test]
fn a_mod_gets_its_socket_and_folders_and_ends_when_turned_off() {
    let (core, places) = core();
    script(&places, "one", "echo \"$GOD_API|$GOD_MOD|$PWD\" >\"$GOD_DATA/out.tmp\"; sleep 1000 & echo $! >\"$GOD_DATA/child\"; mv \"$GOD_DATA/out.tmp\" \"$GOD_DATA/out\"; wait");
    turn(&core, "one", true);
    let out = places.data.join("one/out");
    soon("мод не запустился", || out.exists());
    let (dir, sock) = (places.mods.join("one"), places.run.join("one.sock"));
    assert_eq!(fs::read_to_string(&out).unwrap().trim(), format!("{0}|{1}|{1}", sock.display(), dir.display()));
    assert!(sock.exists() && state(&core, "one") == State::Running);
    let child = fs::read_to_string(places.data.join("one/child")).unwrap();
    // Запущенное модом уходит вместе с ним.
    let alive = || fs::read_to_string(format!("/proc/{}/cmdline", child.trim())).is_ok_and(|c| c.contains("sleep"));
    assert!(alive());
    turn(&core, "one", false);
    soon("мод остался", || !alive());
    assert!(!sock.exists() && lock(&core).ui.mods.is_empty());
}

#[test]
fn a_falling_mod_is_stopped_with_its_last_words() {
    let (core, places) = core();
    script(&places, "one", "echo no such luck >&2; exit 3");
    turn(&core, "one", true);
    soon("мод падает без конца", || matches!(state(&core, "one"), State::Failed(_)));
    let State::Failed(log) = state(&core, "one") else { unreachable!() };
    assert_eq!((log.matches("no such luck").count(), log.matches("[exit 3]").count()), (3, 3), "{log}");
    // Закончивший сам — не упавший.
    script(&places, "two", "exit 0");
    turn(&core, "two", true);
    soon("мод не закончил", || state(&core, "two") == State::Done);
}

#[test]
fn a_downloaded_mod_replaces_the_old_one_only_when_whole() {
    let (_, places) = core();
    let good = pack(&[entry("bin/", 0o755, b'5', b""), entry("bin/one", 0o755, b'0', b"#!/system/bin/sh\n"), entry("mod.json", 0o644, b'0', JSON)]);
    let at = places.mods.join("one");
    fs::create_dir_all(&at).unwrap();
    fs::write(at.join("old"), "").unwrap();

    let new = prepare(&offer(&good, 2), &places, |_, _| Ok(good.clone())).unwrap();
    replace(&new, &at).unwrap();
    assert_eq!(installed(&places.mods).len(), 1);
    assert_eq!((installed(&places.mods)[0].about.version, installed(&places.mods)[0].from.as_str()), (2, OURS));
    let mode = |f: &str| std::os::unix::fs::PermissionsExt::mode(&fs::metadata(at.join(f)).unwrap().permissions()) & 0o100;
    assert!(mode("bin/one") != 0 && mode("mod.json") == 0 && !at.join("old").exists());

    // Чужая сумма, обрыв, другая версия, нет описания.
    let mut other = good.clone();
    other[20] ^= 1;
    assert!(prepare(&offer(&good, 2), &places, |_, _| Ok(other.clone())).is_err());
    for raw in [&good[..good.len() / 2], &pack(&[entry("x", 0o644, b'0', b"")])] {
        assert!(prepare(&offer(raw, 2), &places, |_, _| Ok(raw.to_vec())).is_err());
    }
    assert!(prepare(&offer(&good, 3), &places, |_, _| Ok(good.clone())).is_err());
    assert!(!places.mods.join(".one.new").exists() && at.join("bin/one").exists());
}

#[test]
fn archives_cannot_write_outside_their_folder() {
    let (_, places) = core();
    for (i, bad) in [entry("../evil", 0o644, b'0', b"x"), entry("/data/evil", 0o644, b'0', b"x"), entry("a/../../evil", 0o644, b'0', b"x"), entry("link", 0o777, b'2', b"")].into_iter().enumerate() {
        let to = places.mods.join(format!("t{i}"));
        fs::create_dir_all(&to).unwrap();
        assert!(unpack(&pack(&[bad])[..], &to).is_err(), "{i}");
        assert_eq!(fs::read_dir(&to).unwrap().count(), 0);
    }
    assert!(!places.mods.join("evil").exists());
}

#[test]
fn the_catalogue_keeps_what_fits_this_phone() {
    let one = |name: &str, files: &str| format!(r#"{{"name": "{name}", "version": 1, "files": {{{files}}}}}"#);
    let file = |url: &str, size: u64| format!(r#"{{"url": "{url}", "size": {size}, "sha256": "{}"}}"#, "0".repeat(64));
    let ours = "v2/a.tar.gz".to_string();
    let all = [
        one("any", &format!(r#""any": {}"#, file(&ours, 5))),
        one("mine", &format!(r#""{}": {}"#, std::env::consts::ARCH, file(&ours, 5))),
        one("other", &format!(r#""mips": {}"#, file(&ours, 5))),
        one("far", &format!(r#""any": {}"#, file("http://example.com/a.tar.gz", 5))),
        one("big", &format!(r#""any": {}"#, file(&ours, MAX_ARCHIVE + 1))),
        one("../up", &format!(r#""any": {}"#, file(&ours, 5))),
        r#"{"from": "future"}"#.into(),
    ];
    let found = parse(format!(r#"{{"format": 2, "mods": [{}]}}"#, all.join(",")).as_bytes(), OURS).unwrap();
    assert_eq!(found.iter().map(|o| o.about.name.as_str()).collect::<Vec<_>>(), ["any", "mine"]);
    assert_eq!(found[0].file().unwrap().url, format!("{OURS}v2/a.tar.gz"));
    assert!(parse(b"<html>", OURS).is_err());
}

#[test]
fn mods_of_the_old_format_are_named_and_not_started() {
    let (core, places) = core();
    let dir = places.mods.join("dsuset");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("mod.json"), r#"{"name":"dsuset","version":1,"main":"dsuset.DsuSet"}"#).unwrap();
    reload(&core);
    let view = lock(&core).mod_host.view(&crate::state::Ui::default());
    assert!(!view.installed[0].it.broken.is_empty());
    delete(&core, "dsuset");
    soon("мод не удалился", || lock(&core).mod_host.installed.is_empty());
    assert!(!dir.exists());
}

#[test]
fn repositories_are_written_in_any_usual_way() {
    for text in ["god-termux/mods", " God-Termux/mods ", "github.com/god-termux/mods", "https://github.com/god-termux/mods.git", OURS, "https://god-termux.github.io/mods/v2/index.json"] {
        assert_eq!(address(text).as_deref(), Some(OURS), "{text}");
    }
    assert_eq!(address("me/me.github.io").as_deref(), Some("https://me.github.io/"));
    assert_eq!(address("https://mods.example.com:8443/a/b").as_deref(), Some("https://mods.example.com:8443/a/b/"));
    for text in ["", "mods", "http://example.com/", "https://", "https://a b.com/", "a/../b", "https://example.com/../x", "a/b/c", "https://me@evil.com/", "file:///data"] {
        assert_eq!(address(text), None, "{text}");
    }
    assert_eq!([title(OURS), title("https://me.github.io/"), title("https://x.com/a/")], ["god-termux/mods", "me/me.github.io", "x.com/a"]);
}

#[test]
fn our_repository_is_the_only_one_until_others_are_added() {
    let (core, places) = core();
    assert_eq!(lock(&core).ui.mod_repos, [Repo { at: OURS.into(), on: true }]);
    assert!(!add_repo(&core, "nonsense") && add_repo(&core, "friend/mods") && add_repo(&core, "friend/mods"));
    assert_eq!(lock(&core).ui.mod_repos.len(), 2);

    // Мод с тем же именем из чужого репозитория не выдаёт себя за обновление.
    let raw = pack(&[entry("mod.json", 0o644, b'0', JSON)]);
    let new = prepare(&offer(&raw, 2), &places, |_, _| Ok(raw.clone())).unwrap();
    replace(&new, &places.mods.join("one")).unwrap();
    reload(&core);
    let update = |from: &str| {
        let mut c = lock(&core);
        c.mod_host.offers = vec![Offer { from: from.into(), ..offer(&raw, 9) }];
        let view = c.mod_host.view(&c.ui);
        assert!(view.offers.is_empty());
        view.installed[0].update
    };
    assert!(update("https://friend.github.io/mods/").is_none() && update(OURS).is_some());

    // Выключенный репозиторий больше ничего не предлагает, а мод остаётся.
    change_repos(&core, |all| all[0].on = false);
    let c = lock(&core);
    assert!(c.mod_host.offers.is_empty() && c.mod_host.installed.len() == 1);
}
