//! Беспроводная отладка этого телефона: её настройки в окошке поверх приложения и поиск адреса.
//!
//! Адрес нужен `dsu`, он читает его из `$PREFIX/tmp/adb-connect-port` и `adb-pair-port`.
//! Поиск работает, только пока открыта страница «Привилегированный шелл».
use crate::{
    java::{self, lock, ActivityOptions, ComponentName, Intent, NsdManager, NsdServiceInfo, Rect},
    jni_bridge::with_activity,
    paths::paths,
};
use jni::{errors::Result, objects::{JObject, JString}, refs::Global, Env};
use std::{
    collections::VecDeque,
    fs,
    net::{IpAddr, UdpSocket},
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};

const TYPES: [(&str, &str); 2] = [("_adb-tls-connect._tcp", "adb-connect-port"), ("_adb-tls-pairing._tcp", "adb-pair-port")];

struct Finder {
    nsd: Global<NsdManager<'static>>,
    listeners: Vec<Global<java::Rust<'static>>>,
    /// Android выясняет адреса по одному. Первый в очереди сейчас у него.
    queue: VecDeque<(Global<NsdServiceInfo<'static>>, u32)>,
}

static FINDER: Mutex<Option<Finder>> = Mutex::new(None);

fn file(name: &str) -> PathBuf {
    Path::new(paths().prefix()).join("tmp").join(name)
}

/// Файл с адресом для службы такого вида. Android дописывает к виду точки с разных сторон.
fn file_for(kind: &str) -> Option<&'static str> {
    TYPES.iter().find(|(t, _)| kind.contains(t)).map(|(_, f)| *f)
}

/// Адрес службы, если она на этом же телефоне: чужие телефоны в сети Wi‑Fi тоже видны.
fn own(host: &str, port: i32) -> Option<String> {
    let ip: IpAddr = host.split('%').next()?.parse().ok()?;
    let ours = match ip {
        IpAddr::V4(_) => UdpSocket::bind((ip, 0)).is_ok(),
        // У адреса fe80:: занять порт без номера сети нельзя, поэтому сверяется список.
        IpAddr::V6(v6) => fs::read_to_string("/proc/net/if_inet6")
            .is_ok_and(|all| all.contains(&v6.octets().map(|b| format!("{b:02x}")).concat())),
    };
    (ours && (1..=65535).contains(&port)).then(|| if ip.is_ipv4() { format!("{ip}:{port}") } else { format!("127.0.0.1:{port}") })
}

pub fn watch(on: bool) {
    if on {
        if lock(&FINDER).is_none() {
            // Прошлый адрес мог устареть, живой найдётся за секунду.
            TYPES.iter().for_each(|(_, name)| drop(fs::remove_file(file(name))));
            java::on_main(start);
        }
    } else if let Some(f) = lock(&FINDER).take() {
        java::on_main(move |env| {
            for l in &f.listeners {
                f.nsd.stop_service_discovery(env, l.as_discovery())?;
            }
            Ok(())
        });
    }
}

fn start(_: &mut Env) -> Result<()> {
    // Страницу могли закрыть, пока задача ждала очереди.
    let open = crate::CORE.get().is_some_and(|c| crate::lock(c).pages.kind == Some(crate::pages::PageKind::Adb));
    if !open || lock(&FINDER).is_some() {
        return Ok(());
    }
    let found = with_activity("поиск отладки", |env, act| {
        let nsd = java::service::<NsdManager>(env, &act.as_context(), "servicediscovery")?;
        let mut listeners = Vec::new();
        for (kind, _) in TYPES {
            let (kind, listener) = (JString::new(env, kind)?, java::Rust::new(env, 0)?);
            nsd.discover_services(env, kind, 1, listener.as_discovery())?;
            listeners.push(env.new_global_ref(listener)?);
        }
        Ok(Finder { nsd: env.new_global_ref(nsd)?, listeners, queue: VecDeque::new() })
    });
    *lock(&FINDER) = found;
    Ok(())
}

/// Спрашивает адрес первой службы из очереди.
fn resolve(env: &mut Env, f: &Finder) -> Result<()> {
    let Some((info, _)) = f.queue.front() else { return Ok(()) };
    let listener = java::Rust::new(env, 0)?;
    f.nsd.resolve_service(env, info, listener.as_resolve())
}

/// События `NsdManager`, приходят через `Rust.java`.
pub fn event(env: &mut Env, name: &str, arg: &JObject, code: i32) -> Result<()> {
    if name == "nsd error" {
        log::warn!("поиск отладки не запустился: {code}");
        return Ok(());
    }
    let info = env.new_cast_global_ref::<NsdServiceInfo>(arg)?;
    let mut finder = lock(&FINDER);
    // Страницу успели закрыть.
    let Some(f) = finder.as_mut() else { return Ok(()) };
    match name {
        "nsd found" => {
            f.queue.push_back((info, 0));
            if f.queue.len() == 1 {
                resolve(env, f)?;
            }
            return Ok(());
        }
        "nsd lost" => {
            let kind = info.get_service_type(env)?;
            let kind = java::text(env, kind)?.unwrap_or_default();
            if let Some(name) = file_for(&kind) {
                let _ = fs::remove_file(file(name));
            }
        }
        "nsd failed" => {
            // Временная ошибка: служба встаёт в конец очереди, но не больше пяти раз.
            if let Some((info, tries)) = f.queue.pop_front().filter(|q| q.1 < 5) {
                f.queue.push_back((info, tries + 1));
            }
            drop(finder);
            std::thread::spawn(|| {
                std::thread::sleep(Duration::from_millis(500));
                java::on_main(|env| lock(&FINDER).as_ref().map_or(Ok(()), |f| resolve(env, f)));
            });
            return Ok(());
        }
        _ => {
            f.queue.pop_front();
            let (kind, host, port) = (info.get_service_type(env)?, info.get_host(env)?, info.get_port(env)?);
            let kind = java::text(env, kind)?.unwrap_or_default();
            if !host.is_null() {
                let host = host.get_host_address(env)?;
                let host = java::text(env, host)?.unwrap_or_default();
                if let (Some(name), Some(address)) = (file_for(&kind), own(&host, port)) {
                    let _ = fs::create_dir_all(file(""));
                    let _ = fs::write(file(name), format!("{address}\n"));
                }
            }
            resolve(env, f)?;
        }
    }
    drop(finder);
    if let Some(core) = crate::CORE.get() {
        crate::pages::refresh(core);
    }
    Ok(())
}

const NEW_TASK: i32 = 0x1000_0000;
const MULTIPLE_TASK: i32 = 0x0800_0000;
/// `WINDOWING_MODE_FREEFORM`
const FREEFORM: i32 = 5;

/// Открывает «Беспроводную отладку» окошком в верхней части экрана: поле для кода остаётся видно,
/// а окно с кодом не закрывается, как при переходе между приложениями. `size` — экран в пикселях.
pub fn open_settings(size: (f32, f32)) {
    let open = |small: bool| {
        with_activity("беспроводная отладка", |env, act| {
            // Так настройки открывает плитка «Беспроводная отладка» из шторки.
            let action = JString::new(env, "android.service.quicksettings.action.QS_TILE_PREFERENCES")?;
            let intent = Intent::with_action(env, action)?;
            let package = JString::new(env, "com.android.settings")?;
            let class = JString::new(env, "com.android.settings.development.qstile.DevelopmentTiles$WirelessDebugging")?;
            let tile = ComponentName::new(env, &package, class)?;
            let key = JString::new(env, "android.intent.extra.COMPONENT_NAME")?;
            intent.set_package(env, package)?;
            intent.put_parcelable(env, key, tile.as_parcelable())?;
            // Если настройки остановятся на «Для разработчиков», нужный пункт будет выделен.
            let (key, value) = (JString::new(env, ":settings:fragment_args_key")?, JString::new(env, "toggle_adb_wireless")?);
            intent.put_string(env, key, value)?;
            intent.add_flags(env, NEW_TASK | MULTIPLE_TASK)?;
            if !small {
                return act.as_context().start_activity(env, intent);
            }
            let at = |part: f32, all: f32| (part * all) as i32;
            let area = Rect::new(env, at(0.05, size.0), at(0.05, size.1), at(0.95, size.0), at(0.5, size.1))?;
            let options = ActivityOptions::make_basic(env)?;
            options.set_launch_bounds(env, area)?;
            let options = options.to_bundle(env)?;
            let mode = JString::new(env, "android.activity.windowingMode")?;
            options.put_int(env, mode, FREEFORM)?;
            act.as_context().start_activity_with(env, intent, options)
        })
        .is_some()
    };
    if !open(true) && !open(false) {
        crate::android::open_dev_settings();
    }
}

#[cfg(test)]
#[test]
fn only_this_phone_is_taken() {
    assert_eq!(own("127.0.0.1", 40000).as_deref(), Some("127.0.0.1:40000"));
    assert_eq!(own("::1", 40000).as_deref(), Some("127.0.0.1:40000").filter(|_| fs::read("/proc/net/if_inet6").is_ok()));
    assert_eq!(own("203.0.113.7", 40000), None);
    assert_eq!(own("127.0.0.1", 0), None);
    assert_eq!(own("", 5), None);
    assert_eq!(file_for("._adb-tls-pairing._tcp"), Some("adb-pair-port"));
    assert_eq!(file_for("_adb-tls-connect._tcp."), Some("adb-connect-port"));
    assert_eq!(file_for("_http._tcp"), None);
}
