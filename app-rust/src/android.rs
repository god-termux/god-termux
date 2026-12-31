//! Буфер обмена, ссылки, настройки, вибрация и сведения о пакете.
use crate::i18n::tr;
use crate::{
    java::{self, text, Activity, ClipData, ClipboardManager, Intent, PackageInfo, PowerManager, Uri, VibrationEffect, Vibrator},
    jni_bridge::{toast, with_activity},
};
use jni::{
    errors::Result,
    objects::{JCharSequence, JString},
    Env,
};
use std::{fmt::Display, fs};

#[cfg(test)]
thread_local!(static CLIP: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) });
#[cfg(test)]
pub fn set_clipboard(value: &str) {
    CLIP.set(value.into());
}
#[cfg(test)]
pub fn get_clipboard() -> String {
    CLIP.with_borrow(Clone::clone)
}

#[cfg(not(test))]
pub fn set_clipboard(value: &str) {
    with_activity("буфер обмена", |env, act| {
        let manager = java::service::<ClipboardManager>(env, &act.as_context(), "clipboard")?;
        let (label, value) = (JString::new(env, "Terminal")?, JString::new(env, value)?);
        let (label, value) = (env.as_cast::<JCharSequence>(&label)?, env.as_cast::<JCharSequence>(&value)?);
        let clip = ClipData::new_plain_text(env, label, value)?;
        manager.set_primary_clip(env, clip)
    });
}

#[cfg(not(test))]
pub fn get_clipboard() -> String {
    with_activity("буфер обмена", |env, act| {
        let clip = java::service::<ClipboardManager>(env, &act.as_context(), "clipboard")?.get_primary_clip(env)?;
        if clip.is_null() || clip.get_item_count(env)? == 0 {
            return Ok(None);
        }
        let value = clip.get_item_at(env, 0)?.coerce_to_text(env, act.as_context())?;
        text(env, value)
    })
    .flatten()
    .unwrap_or_default()
}

pub fn start(env: &mut Env, act: &Activity, action: &str, uri: Option<&str>) -> Result<()> {
    let action = JString::new(env, action)?;
    let intent = Intent::with_action(env, action)?;
    if let Some(uri) = uri {
        let uri = JString::new(env, uri)?;
        let uri = Uri::parse(env, uri)?;
        intent.set_data(env, uri)?;
    }
    act.as_context().start_activity(env, intent)
}

fn open(action: &str, uri: Option<&str>, error: &str) {
    if with_activity(action, |env, act| start(env, act, action, uri)).is_none() {
        toast(error);
    }
}

pub fn open_url(url: &str) {
    open("android.intent.action.VIEW", Some(url), tr("Нет приложения для этой ссылки", "No app can open this link"));
}

pub fn open_dev_settings() {
    open("android.settings.APPLICATION_DEVELOPMENT_SETTINGS", None, tr("Не удалось открыть настройки", "Could not open settings"));
}

/// Просит Android не ограничивать приложение в фоне, а если уже разрешено, открывает список.
pub fn request_unrestricted() {
    let error = tr("Не удалось открыть настройки", "Could not open settings");
    if is_unrestricted() {
        return open("android.settings.IGNORE_BATTERY_OPTIMIZATION_SETTINGS", None, error);
    }
    let package = format!("package:{}", crate::paths::paths().package);
    open("android.settings.REQUEST_IGNORE_BATTERY_OPTIMIZATIONS", Some(&package), error);
}

pub fn is_unrestricted() -> bool {
    with_activity("работа в фоне", |env, act| {
        let package = JString::new(env, &crate::paths::paths().package)?;
        java::service::<PowerManager>(env, &act.as_context(), "power")?.is_ignoring_battery_optimizations(env, package)
    })
    .unwrap_or(false)
}

pub fn share_text(title: &str, value: &str) {
    if value.is_empty() {
        return;
    }
    with_activity("«Поделиться»", |env, act| {
        let action = JString::new(env, "android.intent.action.SEND")?;
        let send = Intent::with_action(env, action)?;
        let (kind, key) = (JString::new(env, "text/plain")?, JString::new(env, "android.intent.extra.TEXT")?);
        let (value, title) = (JString::new(env, value)?, JString::new(env, title)?);
        send.set_type(env, kind)?;
        send.put_string(env, key, value)?;
        let chooser = Intent::create_chooser(env, send, env.as_cast::<JCharSequence>(&title)?)?;
        act.as_context().start_activity(env, chooser)
    });
}

pub(crate) fn vibrate(ms: i64) {
    with_activity("вибрация", |env, act| {
        let effect = VibrationEffect::create_one_shot(env, ms, -1)?; // DEFAULT_AMPLITUDE
        java::service::<Vibrator>(env, &act.as_context(), "vibrator")?.vibrate(env, effect)
    });
}

/// Сколько байт телефон принял и отдал с включения.
pub fn traffic() -> Option<[u64; 2]> {
    let all = java::with_env("счётчик сети", |env| {
        Ok([java::TrafficStats::get_total_rx_bytes(env)?, java::TrafficStats::get_total_tx_bytes(env)?])
    })?;
    // -1: телефон не считает.
    Some([u64::try_from(all[0]).ok()?, u64::try_from(all[1]).ok()?])
}

fn package<'a>(env: &mut Env<'a>, act: &Activity, name: &str) -> Result<PackageInfo<'a>> {
    let name = JString::new(env, name)?;
    act.as_context().get_package_manager(env)?.get_package_info(env, name, 0)
}

/// Номер и имя установленной сборки.
pub fn version() -> Option<(u64, String)> {
    with_activity("номер сборки", |env, act| {
        let info = package(env, act, crate::paths::paths().package.as_str())?;
        let name = info.version_name(env)?;
        Ok((info.get_long_version_code(env)? as u64, text(env, name)?.unwrap_or_default()))
    })
}

fn pid_of(package: &str) -> Option<String> {
    let process = |name: &str| fs::read(format!("/proc/{name}/cmdline")).ok();
    let names = fs::read_dir("/proc").ok()?.flatten().filter_map(|e| e.file_name().into_string().ok());
    names
        .filter(|n| n.bytes().all(|b| b.is_ascii_digit()))
        .find(|n| process(n).is_some_and(|line| line.split(|&b| b == 0).next() == Some(package.as_bytes())))
}

/// Переменные `TERMUX_*`, которые Termux передаёт оболочке.
pub fn termux_env() -> Vec<(String, String)> {
    const DEBUGGABLE: i32 = 1 << 1;
    const EXTERNAL_STORAGE: i32 = 1 << 18;
    let name = crate::paths::paths().package.as_str();
    let mut vars = Vec::new();
    let mut set = |key: &str, value: &dyn Display| {
        let value = value.to_string();
        if !value.contains(['\n', '\r', '\0']) {
            vars.push((key.to_string(), value));
        }
    };
    with_activity("сведения о приложении", |env, act| {
        let info = package(env, act, name)?;
        let app = info.application_info(env)?;
        let version = info.version_name(env)?;
        if let Some(version) = text(env, version)? {
            set("TERMUX_VERSION", &version);
            set("TERMUX_APP__VERSION_NAME", &version);
        }
        set("TERMUX_APP__VERSION_CODE", &info.get_long_version_code(env)?);
        set("TERMUX_APP__UID", &app.uid(env)?);
        set("TERMUX_APP__TARGET_SDK", &app.target_sdk(env)?);
        let flags = app.flags(env)?;
        set("TERMUX_APP__IS_DEBUGGABLE_BUILD", &(flags & DEBUGGABLE != 0));
        set("TERMUX_APP__IS_INSTALLED_ON_EXTERNAL_STORAGE", &(flags & EXTERNAL_STORAGE != 0));
        let (apk, data) = (app.source_dir(env)?, app.data_dir(env)?);
        if let Some(apk) = text(env, apk)? {
            set("TERMUX_APP__APK_PATH", &apk);
        }
        if let Some(data) = text(env, data)? {
            set("TERMUX_APP__FILES_DIR", &format!("{data}/files"));
        }
        Ok(())
    });
    if let Some(pid) = pid_of(name) {
        set("TERMUX_APP__PID", &pid);
    }
    set("TERMUX_APP__PACKAGE_NAME", &name);
    set("TERMUX_APP__PACKAGE_MANAGER", &"apt");
    set("TERMUX_APP__PACKAGE_VARIANT", &"apt-android-7");
    if !crate::paths::paths().standalone() {
        let api = with_activity("Termux:API", |env, act| {
            let info = package(env, act, "com.termux.api")?;
            let version = info.version_name(env)?;
            Ok(if info.application_info(env)?.enabled(env)? { text(env, version)? } else { None })
        });
        if let Some(version) = api.flatten() {
            set("TERMUX_API_APP__VERSION_NAME", &version);
        }
    }
    vars
}
