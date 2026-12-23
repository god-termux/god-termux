//! Вызовы Android прямо из Rust. В Java остаётся то, что обязано быть классом
//! или работать в главном потоке: окно, служба, ввод и разрешения.
use crate::jni_bridge::{toast, with_env};
use jni_android::{
    errors::Result,
    objects::{JObject, JString, JValue},
    JNIEnv,
};
use std::{fmt::Display, fs};

const STRING: &str = "Ljava/lang/String;";

/// Даёт окно приложения. Ссылки освобождаются сразу: потоки сеансов живут долго.
fn with_activity<R>(f: impl FnOnce(&mut JNIEnv, &JObject) -> Result<R>) -> Option<R> {
    with_env(|env, _| {
        let ptr = gpui_mobile::android::jni::activity_as_ptr();
        if ptr.is_null() {
            return None;
        }
        // SAFETY: ссылкой на окно владеет gpui-mobile; `JObject` её не удаляет.
        let activity = unsafe { JObject::from_raw(ptr.cast()) };
        env.with_local_frame(32, |env| f(env, &activity)).ok()
    })
}

fn service<'a>(env: &mut JNIEnv<'a>, act: &JObject, name: &str) -> Result<JObject<'a>> {
    let name = env.new_string(name)?;
    env.call_method(act, "getSystemService", "(Ljava/lang/String;)Ljava/lang/Object;", &[(&name).into()])?.l()
}

/// `toString()` объекта; `None` для `null`.
fn text(env: &mut JNIEnv, object: JObject) -> Result<Option<String>> {
    if object.is_null() {
        return Ok(None);
    }
    let string = JString::from(env.call_method(object, "toString", format!("(){STRING}"), &[])?.l()?);
    let out = env.get_string(&string)?.into();
    Ok(Some(out))
}

pub fn set_clipboard(value: &str) {
    with_activity(|env, act| {
        let manager = service(env, act, "clipboard")?;
        let (label, value) = (env.new_string("Terminal")?, env.new_string(value)?);
        let clip = env.call_static_method(
            "android/content/ClipData",
            "newPlainText",
            "(Ljava/lang/CharSequence;Ljava/lang/CharSequence;)Landroid/content/ClipData;",
            &[(&label).into(), (&value).into()],
        )?;
        env.call_method(manager, "setPrimaryClip", "(Landroid/content/ClipData;)V", &[clip.borrow()])?;
        Ok(())
    });
}

pub fn get_clipboard() -> String {
    with_activity(|env, act| {
        let manager = service(env, act, "clipboard")?;
        let clip = env.call_method(manager, "getPrimaryClip", "()Landroid/content/ClipData;", &[])?.l()?;
        if clip.is_null() || env.call_method(&clip, "getItemCount", "()I", &[])?.i()? == 0 {
            return Ok(None);
        }
        let item =
            env.call_method(clip, "getItemAt", "(I)Landroid/content/ClipData$Item;", &[JValue::Int(0)])?.l()?;
        let value = env.call_method(
            item,
            "coerceToText",
            "(Landroid/content/Context;)Ljava/lang/CharSequence;",
            &[act.into()],
        )?;
        text(env, value.l()?)
    })
    .flatten()
    .unwrap_or_default()
}

fn intent<'a>(env: &mut JNIEnv<'a>, action: &str, uri: Option<&str>) -> Result<JObject<'a>> {
    let action = env.new_string(action)?;
    let intent = env.new_object("android/content/Intent", "(Ljava/lang/String;)V", &[(&action).into()])?;
    if let Some(uri) = uri {
        let uri = env.new_string(uri)?;
        let uri = env.call_static_method(
            "android/net/Uri",
            "parse",
            "(Ljava/lang/String;)Landroid/net/Uri;",
            &[(&uri).into()],
        )?;
        env.call_method(&intent, "setData", "(Landroid/net/Uri;)Landroid/content/Intent;", &[uri.borrow()])?;
    }
    Ok(intent)
}

fn start(env: &mut JNIEnv, act: &JObject, intent: &JObject) -> Result<()> {
    env.call_method(act, "startActivity", "(Landroid/content/Intent;)V", &[intent.into()])?.v()
}

fn open(action: &str, uri: Option<&str>, error: &str) {
    let opened = with_activity(|env, act| {
        let intent = intent(env, action, uri)?;
        start(env, act, &intent)
    });
    if opened.is_none() {
        toast(error);
    }
}

pub fn open_url(url: &str) {
    open("android.intent.action.VIEW", Some(url), "Нет приложения для этой ссылки");
}

pub fn open_dev_settings() {
    open("android.settings.APPLICATION_DEVELOPMENT_SETTINGS", None, "Не удалось открыть настройки");
}

/// Просит Android не ограничивать приложение в фоне, а если уже разрешено, открывает список.
pub fn request_unrestricted() {
    let error = "Не удалось открыть настройки";
    if is_unrestricted() {
        return open("android.settings.IGNORE_BATTERY_OPTIMIZATION_SETTINGS", None, error);
    }
    let package = format!("package:{}", crate::paths::paths().package);
    open("android.settings.REQUEST_IGNORE_BATTERY_OPTIMIZATIONS", Some(&package), error);
}

pub fn is_unrestricted() -> bool {
    with_activity(|env, act| {
        let power = service(env, act, "power")?;
        let package = env.new_string(&crate::paths::paths().package)?;
        env.call_method(power, "isIgnoringBatteryOptimizations", "(Ljava/lang/String;)Z", &[(&package).into()])?.z()
    })
    .unwrap_or(false)
}

pub fn share_text(title: &str, value: &str) {
    if value.is_empty() {
        return;
    }
    with_activity(|env, act| {
        let send = intent(env, "android.intent.action.SEND", None)?;
        let (kind, key) = (env.new_string("text/plain")?, env.new_string("android.intent.extra.TEXT")?);
        let (value, title) = (env.new_string(value)?, env.new_string(title)?);
        env.call_method(&send, "setType", "(Ljava/lang/String;)Landroid/content/Intent;", &[(&kind).into()])?;
        env.call_method(
            &send,
            "putExtra",
            "(Ljava/lang/String;Ljava/lang/String;)Landroid/content/Intent;",
            &[(&key).into(), (&value).into()],
        )?;
        let chooser = env.call_static_method(
            "android/content/Intent",
            "createChooser",
            "(Landroid/content/Intent;Ljava/lang/CharSequence;)Landroid/content/Intent;",
            &[(&send).into(), (&title).into()],
        )?;
        start(env, act, &chooser.l()?)
    });
}

pub(crate) fn vibrate(ms: i64) {
    with_activity(|env, act| {
        let vibrator = service(env, act, "vibrator")?;
        let effect = env.call_static_method(
            "android/os/VibrationEffect",
            "createOneShot",
            "(JI)Landroid/os/VibrationEffect;",
            &[JValue::Long(ms), JValue::Int(-1)], // DEFAULT_AMPLITUDE
        )?;
        env.call_method(vibrator, "vibrate", "(Landroid/os/VibrationEffect;)V", &[effect.borrow()])?;
        Ok(())
    });
}

/// `PackageInfo` и `ApplicationInfo` установленного пакета.
fn package<'a>(env: &mut JNIEnv<'a>, act: &JObject, name: &str) -> Result<(JObject<'a>, JObject<'a>)> {
    let manager =
        env.call_method(act, "getPackageManager", "()Landroid/content/pm/PackageManager;", &[])?.l()?;
    let name = env.new_string(name)?;
    let info = env
        .call_method(
            manager,
            "getPackageInfo",
            "(Ljava/lang/String;I)Landroid/content/pm/PackageInfo;",
            &[(&name).into(), JValue::Int(0)],
        )?
        .l()?;
    let app = env.get_field(&info, "applicationInfo", "Landroid/content/pm/ApplicationInfo;")?.l()?;
    Ok((info, app))
}

fn string_field(env: &mut JNIEnv, object: &JObject, name: &str) -> Result<Option<String>> {
    let value = env.get_field(object, name, STRING)?.l()?;
    text(env, value)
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
    with_activity(|env, act| {
        let (info, app) = package(env, act, name)?;
        if let Some(version) = string_field(env, &info, "versionName")? {
            set("TERMUX_VERSION", &version);
            set("TERMUX_APP__VERSION_NAME", &version);
        }
        set("TERMUX_APP__VERSION_CODE", &env.call_method(&info, "getLongVersionCode", "()J", &[])?.j()?);
        set("TERMUX_APP__UID", &env.get_field(&app, "uid", "I")?.i()?);
        set("TERMUX_APP__TARGET_SDK", &env.get_field(&app, "targetSdkVersion", "I")?.i()?);
        let flags = env.get_field(&app, "flags", "I")?.i()?;
        set("TERMUX_APP__IS_DEBUGGABLE_BUILD", &(flags & DEBUGGABLE != 0));
        set("TERMUX_APP__IS_INSTALLED_ON_EXTERNAL_STORAGE", &(flags & EXTERNAL_STORAGE != 0));
        if let Some(apk) = string_field(env, &app, "sourceDir")? {
            set("TERMUX_APP__APK_PATH", &apk);
        }
        if let Some(data) = string_field(env, &app, "dataDir")? {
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
        let api = with_activity(|env, act| {
            let (info, app) = package(env, act, "com.termux.api")?;
            let version = string_field(env, &info, "versionName")?;
            Ok(version.filter(|_| env.get_field(&app, "enabled", "Z").and_then(|v| v.z()).unwrap_or(false)))
        });
        if let Some(version) = api.flatten() {
            set("TERMUX_API_APP__VERSION_NAME", &version);
        }
    }
    vars
}
