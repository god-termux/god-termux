//! Thin thread-safe JNI bridge to `dev.gpui.mobile.TerminalActivity` and `TerminalService`.
//!
//! Keeps Android OS concerns (clipboard, intents, window flags, haptics, foreground notification,
//! and IME/system-bar insets) isolated behind plain Rust functions.

use jni_android::{
    objects::{JClass, JObject, JString, JValue},
    sys::{jboolean, jint, JNI_TRUE},
    JNIEnv, JavaVM,
};
use std::sync::{
    atomic::{AtomicI32, Ordering},
    Mutex, OnceLock,
};

const ACTIVITY_CLASS: &str = "dev/gpui/mobile/TerminalActivity";

static INSET_TOP_PX: AtomicI32 = AtomicI32::new(0);
static INSET_BOTTOM_PX: AtomicI32 = AtomicI32::new(0);
static INSET_IME_BOTTOM_PX: AtomicI32 = AtomicI32::new(0);

pub enum ImeEvent {
    Direct(String),
    Macro(i32, String),
    Draft(String),
    SendDraft(String),
}

type GlobalCallbacks = (
    Box<dyn Fn() + Send + Sync>,
    Box<dyn Fn(ImeEvent) + Send + Sync>,
    Box<dyn Fn(i32, i32, bool, bool, bool) -> bool + Send + Sync>,
    Box<dyn Fn(i32) + Send + Sync>,
);

static CALLBACKS: OnceLock<Mutex<Option<GlobalCallbacks>>> = OnceLock::new();

pub fn register_callbacks(
    on_repaint: impl Fn() + Send + Sync + 'static,
    on_commit_text: impl Fn(ImeEvent) + Send + Sync + 'static,
    on_hardware_key: impl Fn(i32, i32, bool, bool, bool) -> bool + Send + Sync + 'static,
    on_service_action: impl Fn(i32) + Send + Sync + 'static,
) {
    let slot = CALLBACKS.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = slot.lock() {
        *guard = Some((
            Box::new(on_repaint),
            Box::new(on_commit_text),
            Box::new(on_hardware_key),
            Box::new(on_service_action),
        ));
    }
}

/// Returns `(top_px, system_bottom_px, ime_bottom_px)` reported by Android `WindowInsets`.
pub fn insets_px() -> (i32, i32, i32) {
    (
        INSET_TOP_PX.load(Ordering::Relaxed),
        INSET_BOTTOM_PX.load(Ordering::Relaxed),
        INSET_IME_BOTTOM_PX.load(Ordering::Relaxed),
    )
}

fn with_env<R>(f: impl FnOnce(&mut JNIEnv<'_>, JClass<'_>) -> Option<R>) -> Option<R> {
    let _p = crate::prof::scope("jni.call");
    let vm_ptr = gpui_mobile::android::jni::java_vm();
    if vm_ptr.is_null() {
        return None;
    }
    // SAFETY: `java_vm()` returns the valid process `JavaVM*` initialized by `gpui-mobile`.
    let vm = unsafe { JavaVM::from_raw(vm_ptr.cast()) }.ok()?;
    let mut env = vm.attach_current_thread_as_daemon().ok()?;
    let activity_ptr = gpui_mobile::android::jni::activity_as_ptr();
    let cls = if !activity_ptr.is_null() {
        // SAFETY: `activity_as_ptr()` is a valid JNI reference to the host Activity instance,
        // whose class loader knows `dev.gpui.mobile.TerminalActivity` from any native thread.
        let activity_obj = unsafe { JObject::from_raw(activity_ptr.cast()) };
        let class = env.get_object_class(&activity_obj);
        let _ = activity_obj.into_raw();
        class.ok()?
    } else {
        env.find_class(ACTIVITY_CLASS).ok()?
    };
    let out = f(&mut env, cls);
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_describe();
        let _ = env.exception_clear();
    }
    out
}

/// None returns focus to the raw terminal input connection.
pub fn set_draft(text: Option<&str>) {
    set_editor(text, 1, false);
}

pub fn set_editor(text: Option<&str>, token: i32, multiline: bool) {
    with_env(|env, cls| {
        env.with_local_frame(2, |env| {
            let draft = match text {
                Some(s) => JObject::from(env.new_string(s)?),
                None => JObject::null(),
            };
            env.call_static_method(&cls, "setDraft", "(Ljava/lang/String;IZ)V", &[JValue::Object(&draft), JValue::Int(token), JValue::Bool(multiline as u8)])?;
            Ok::<_, jni_android::errors::Error>(())
        }).ok()
    });
}

pub fn set_clipboard(text: &str) {
    with_env(|env, cls| {
        let jtext = env.new_string(text).ok()?;
        env.call_static_method(
            cls,
            "setClipboardText",
            "(Ljava/lang/String;)V",
            &[JValue::Object(&JObject::from(jtext))],
        )
        .ok()?;
        Some(())
    });
}

pub fn get_clipboard() -> String {
    with_env(|env, cls| {
        let val = env
            .call_static_method(cls, "getClipboardText", "()Ljava/lang/String;", &[])
            .ok()?
            .l()
            .ok()?;
        if val.is_null() {
            return Some(String::new());
        }
        let jstr = JString::from(val);
        let rust_str: String = env.get_string(&jstr).ok()?.into();
        Some(rust_str)
    })
    .unwrap_or_default()
}

pub fn open_url(url: &str) {
    with_env(|env, cls| {
        let jurl = env.new_string(url).ok()?;
        env.call_static_method(
            cls,
            "openUrl",
            "(Ljava/lang/String;)V",
            &[JValue::Object(&JObject::from(jurl))],
        )
        .ok()?;
        Some(())
    });
}

pub fn open_dev_settings() {
    with_env(|env, cls| {
        env.call_static_method(cls, "openDevSettings", "()V", &[]).ok()?;
        Some(())
    });
}

pub fn share_text(title: &str, text: &str) {
    with_env(|env, cls| {
        let jtitle = env.new_string(title).ok()?;
        let jtext = env.new_string(text).ok()?;
        env.call_static_method(
            cls,
            "shareText",
            "(Ljava/lang/String;Ljava/lang/String;)V",
            &[
                JValue::Object(&JObject::from(jtitle)),
                JValue::Object(&JObject::from(jtext)),
            ],
        )
        .ok()?;
        Some(())
    });
}

pub fn set_keep_screen_on(on: bool) {
    with_env(|env, cls| {
        env.call_static_method(cls, "setKeepScreenOn", "(Z)V", &[JValue::Bool(u8::from(on))])
            .ok()?;
        Some(())
    });
}

/// Triggers Android haptic feedback: `0` = key tap, `1` = long press, `2` = bell vibration.
pub fn haptic(kind: i32) {
    with_env(|env, cls| {
        env.call_static_method(cls, "performHaptic", "(I)V", &[JValue::Int(kind)])
            .ok()?;
        Some(())
    });
}

pub fn update_service_notification(session_count: usize, wake_lock_held: bool) {
    with_env(|env, cls| {
        env.call_static_method(
            cls,
            "updateSessionNotification",
            "(IZ)V",
            &[
                JValue::Int(session_count as i32),
                JValue::Bool(u8::from(wake_lock_held)),
            ],
        )
        .ok()?;
        Some(())
    });
}

pub fn toggle_wake_lock() -> bool {
    with_env(|env, cls| {
        env.call_static_method(cls, "toggleWakeLock", "()Z", &[])
            .ok()?
            .z()
            .ok()
    })
    .unwrap_or(false)
}

pub fn is_wake_lock_held() -> bool {
    with_env(|env, cls| {
        env.call_static_method(cls, "isWakeLockHeld", "()Z", &[])
            .ok()?
            .z()
            .ok()
    })
    .unwrap_or(false)
}

pub fn get_termux_env_block() -> Vec<(String, String)> {
    let raw = with_env(|env, cls| {
        let val = env
            .call_static_method(cls, "getTermuxEnvBlock", "()Ljava/lang/String;", &[])
            .ok()?
            .l()
            .ok()?;
        if val.is_null() {
            return Some(String::new());
        }
        let jstr = JString::from(val);
        let s: String = env.get_string(&jstr).ok()?.into();
        Some(s)
    })
    .unwrap_or_default();

    raw.lines()
        .filter_map(|line| {
            let (k, v) = line.split_once('=')?;
            let k = k.trim();
            if k.is_empty() {
                None
            } else {
                Some((k.to_string(), v.to_string()))
            }
        })
        .collect()
}

pub fn request_shutdown() {
    with_env(|env, cls| {
        env.call_static_method(cls, "requestShutdown", "()V", &[])
            .ok()?;
        Some(())
    });
}

#[no_mangle]
pub extern "system" fn Java_dev_gpui_mobile_TerminalActivity_nativeOnInsets(
    _env: JNIEnv,
    _class: JClass,
    top_px: jint,
    bottom_px: jint,
    ime_bottom_px: jint,
) {
    let prev = (
        INSET_TOP_PX.swap(top_px.max(0), Ordering::Relaxed),
        INSET_BOTTOM_PX.swap(bottom_px.max(0), Ordering::Relaxed),
        INSET_IME_BOTTOM_PX.swap(ime_bottom_px.max(0), Ordering::Relaxed),
    );
    if prev != (top_px.max(0), bottom_px.max(0), ime_bottom_px.max(0)) {
        if let Some(slot) = CALLBACKS.get() {
            if let Ok(guard) = slot.lock() {
                if let Some((repaint, _, _, _)) = guard.as_ref() {
                    repaint();
                }
            }
        }
        gpui_mobile::mark_text_input_dirty();
    }
}

#[no_mangle]
pub extern "system" fn Java_dev_gpui_mobile_TerminalActivity_nativeCommitText(
    mut env: JNIEnv,
    _class: JClass,
    input: JString,
    kind: jint,
) {
    let Ok(jstr) = env.get_string(&input) else {
        return;
    };
    let text: String = jstr.into();
    let event = match kind {
        0 if !text.is_empty() => ImeEvent::Direct(text),
        1 => ImeEvent::Draft(text),
        2 => ImeEvent::SendDraft(text),
        3.. => ImeEvent::Macro(kind, text),
        _ => return,
    };
    if let Some(slot) = CALLBACKS.get() {
        if let Ok(guard) = slot.lock() {
            if let Some((_, on_commit, _, _)) = guard.as_ref() {
                on_commit(event);
            }
        }
    }
    gpui_mobile::mark_text_input_dirty();
}

#[no_mangle]
pub extern "system" fn Java_dev_gpui_mobile_TerminalActivity_nativeHardwareKey(
    _env: JNIEnv,
    _class: JClass,
    key_code: jint,
    unicode_char: jint,
    ctrl: jboolean,
    alt: jboolean,
    shift: jboolean,
) -> jboolean {
    let mut handled = false;
    if let Some(slot) = CALLBACKS.get() {
        if let Ok(guard) = slot.lock() {
            if let Some((_, _, on_key, _)) = guard.as_ref() {
                handled = on_key(
                    key_code,
                    unicode_char,
                    ctrl == JNI_TRUE,
                    alt == JNI_TRUE,
                    shift == JNI_TRUE,
                );
            }
        }
    }
    if handled {
        gpui_mobile::mark_text_input_dirty();
        JNI_TRUE
    } else {
        0
    }
}

#[no_mangle]
pub extern "system" fn Java_dev_gpui_mobile_TerminalActivity_nativeServiceAction(
    _env: JNIEnv,
    _class: JClass,
    kind: jint,
) {
    if let Some(slot) = CALLBACKS.get() {
        if let Ok(guard) = slot.lock() {
            if let Some((_, _, _, on_service)) = guard.as_ref() {
                on_service(kind);
            }
        }
    }
    gpui_mobile::mark_text_input_dirty();
}
