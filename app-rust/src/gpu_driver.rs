//! Открытый драйвер PanVK для Mali, который едет внутри APK.
//!
//! В APK он сжат (`assets/gpu/driver.xz`, рядом его номер `id`), при первом включении
//! распаковывается в `files/gpu`. Не подошёл или сломался — работает системный: за этим следит
//! [`gpui_wgpu::own_driver`].
use crate::i18n::tr;
use crate::{lock, Shared};
use android_activity::AndroidApp;
use gpui_wgpu::own_driver::{self, State};
use std::{
    ffi::CStr,
    fs,
    io::{self, BufRead, BufReader, BufWriter, Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering::SeqCst},
        Mutex,
    },
};

struct Bundle {
    app: AndroidApp,
    /// Место распакованного драйвера.
    file: PathBuf,
}

/// Valhall v9: Mali-G57, G68, G77, G78.
const TESTED_GENERATION: u32 = 9;

/// Пусто, если телефону драйвер не нужен или его нет в APK.
static BUNDLE: Mutex<Option<Bundle>> = Mutex::new(None);
static NOTICE: Mutex<Option<String>> = Mutex::new(None);
static UNPACKING: AtomicBool = AtomicBool::new(false);

/// Вызывается до открытия окна, при каждом его создании.
pub fn start(app: &AndroidApp, core: &Shared) {
    // Диагностика: `driver=system` или путь к другому драйверу.
    if let Some(driver) = crate::prof::conf("driver") {
        own_driver::choose((driver != "system").then(|| driver.into()), false);
        return;
    }
    let bundle = find(app);
    let found = bundle.is_some();
    *BUNDLE.lock().unwrap() = bundle;
    let mut on = lock(core).ui.gpu_driver;
    if on.is_none() && found {
        // Искажённую картинку приложение само не заметит, поэтому без спроса драйвер
        // включается только на том поколении, где проверен.
        on = Some(own_driver::system_mali_generation() == Some(TESTED_GENERATION));
        lock(core).ui.gpu_driver = on;
    }
    choose(on == Some(true), false, core);
}

/// Переключатель в настройках. Включить заново — значит дать драйверу ещё одну попытку.
pub fn set(on: bool, core: &Shared) {
    // Отвергнутый файл мог быть испорчен: следующее включение распакует его заново.
    if !on && own_driver::state() == State::Refused {
        if let Some(bundle) = &*BUNDLE.lock().unwrap() {
            let _ = fs::remove_file(&bundle.file);
        }
    }
    choose(on, on, core);
}

/// Подпись к переключателю; `None`, если его не нужно показывать.
pub fn status() -> Option<String> {
    BUNDLE.lock().unwrap().as_ref()?;
    if let Some(notice) = &*NOTICE.lock().unwrap() {
        return Some(notice.clone());
    }
    Some(
        match own_driver::state() {
            State::Off => tr("Выключен, работает системный драйвер. PanVK проверен только на Mali-G57", "Off, the system driver is used. PanVK is tested only on Mali-G57"),
            State::Opening => tr("Включается…", "Turning on…"),
            State::Works => tr("Работает. Быстрее возвращается из фона", "Works. Returns from the background faster"),
            State::Refused => tr("Не подошёл этому телефону, работает системный. Выключите и включите, чтобы попробовать снова", "Does not suit this phone, the system driver is used. Turn it off and on to try again"),
        }
        .into(),
    )
}

pub fn opening() -> bool {
    own_driver::state() == State::Opening
}

fn find(app: &AndroidApp) -> Option<Bundle> {
    if !Path::new("/dev/mali0").exists() {
        return None;
    }
    let mut id = String::new();
    app.asset_manager().open(c"gpu/id")?.read_to_string(&mut id).ok()?;
    let id = id.trim();
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let file = app.internal_data_path()?.join("gpu").join(format!("panvk-{id}.so"));
    Some(Bundle { app: app.clone(), file })
}

fn choose(on: bool, again: bool, core: &Shared) {
    *NOTICE.lock().unwrap() = None;
    let bundle = BUNDLE.lock().unwrap();
    let Some(bundle) = bundle.as_ref().filter(|_| on) else {
        own_driver::choose(None, false);
        return;
    };
    let file = bundle.file.clone();
    if file.exists() {
        own_driver::choose(Some(file), again);
        return;
    }
    // Секунда работы: окно тем временем открывается на системном драйвере.
    *NOTICE.lock().unwrap() = Some(tr("Распаковывается…", "Unpacking…").into());
    if UNPACKING.swap(true, SeqCst) {
        return;
    }
    let (app, core) = (bundle.app.clone(), core.clone());
    std::thread::spawn(move || {
        let result = open(&app, c"gpu/driver.xz").and_then(|packed| unpack(packed, &file));
        UNPACKING.store(false, SeqCst);
        // Пока шла распаковка, драйвер могли выключить.
        let on = lock(&core).ui.gpu_driver == Some(true);
        *NOTICE.lock().unwrap() = None;
        match result {
            Ok(()) if on => own_driver::choose(Some(file), again),
            Ok(()) => {}
            Err(e) => {
                log::error!("gpu driver: {e}");
                *NOTICE.lock().unwrap() = Some(trf!("Не распаковался: {e}. Работает системный драйвер", "Could not unpack: {e}. The system driver is used"));
            }
        }
        lock(&core).repaint();
    });
}

fn open(app: &AndroidApp, name: &CStr) -> io::Result<impl BufRead> {
    let asset = app.asset_manager().open(name).ok_or_else(|| io::Error::other(tr("нет в APK", "not in the APK")))?;
    Ok(BufReader::new(asset))
}

/// Кладёт драйвер на место целиком или никак и убирает драйверы прошлых версий.
fn unpack(mut packed: impl BufRead, file: &Path) -> io::Result<()> {
    let dir = file.parent().ok_or_else(|| io::Error::other(tr("нет папки", "no folder")))?;
    fs::create_dir_all(dir)?;
    for old in fs::read_dir(dir)?.flatten() {
        fs::remove_file(old.path())?;
    }
    let part = file.with_extension("part");
    let mut out = BufWriter::new(fs::File::create(&part)?);
    lzma_rs::xz_decompress(&mut packed, &mut out).map_err(|e| io::Error::other(format!("{e:?}")))?;
    out.flush()?;
    out.get_ref().sync_all()?;
    fs::rename(part, file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn driver_is_unpacked_whole_or_not_at_all() {
        let dir = std::env::temp_dir().join(format!("gpu-driver-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("panvk-old.so"), "old").unwrap();
        let file = dir.join("panvk-1f.so");

        let mut packed = Vec::new();
        lzma_rs::xz_compress(&mut &b"driver"[..], &mut packed).unwrap();
        unpack(&packed[..packed.len() / 2], &file).unwrap_err();
        assert!(!file.exists());

        unpack(&packed[..], &file).unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"driver");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }
}
