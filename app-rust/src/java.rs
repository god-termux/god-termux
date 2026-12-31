//! Привязки к классам Android и единственный вход из Java.
//!
//! Java только сообщает о событиях через `Rust.on`. Решают `jni_bridge.rs` (окно),
//! `editor.rs` (клавиатура), `service.rs` (служба) и `intake.rs` («Поделиться», termux-open).
use jni::{
    errors::Result,
    objects::{JClass, JObject, JString},
    refs::{LoaderContext, Reference},
    sys::jlong,
    Env, JavaVM,
};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicI64, Ordering},
        LazyLock, Mutex, MutexGuard,
    },
};

/// Связывает типы Rust с классами Android и знакомит их друг с другом.
/// Класс и все его методы ищутся при первом обращении, поэтому методы новее Android 9
/// живут в отдельных типах.
macro_rules! android {
    ($($name:ident => $class:literal { $($body:tt)* })*) => {
        android! { @each { $($name => $class,)* } $($name => $class { $($body)* })* }

        /// Ищет все классы с методами и возвращает то, чего в Android не нашлось.
        #[allow(dead_code)]
        pub fn missing(env: &mut Env) -> Vec<String> {
            let mut lost = Vec::new();
            $(if let Err(e) = <$name as jni::refs::Reference>::lookup_class(env, &LoaderContext::None).map(drop) {
                env.exception_clear();
                lost.push(format!("{}: {e}", $class));
            })*
            lost
        }
    };
    (@each $types:tt $($name:ident => $class:literal { $($body:tt)* })*) => {
        $(jni::bind_java_type! { pub $name => $class, type_map = $types, $($body)* })*
    };
}

android! {
    // Свои классы.
    Rust => "dev.gpui.mobile.Rust" {
        constructors { fn new(task: jlong) },
        native_methods {
            static extern fn on { sig = (event: JString, this: JObject, arg: JObject, number: jint) -> jboolean, fn = on },
            static extern fn run_task { sig = (task: jlong), fn = run_task },
        },
        is_instance_of = { runnable: Runnable, insets_listener: InsetsListener, a11y_listener: A11yListener, discovery: DiscoveryListener, resolve: ResolveListener },
    }
    Editor => "dev.gpui.mobile.Editor" {
        constructors { fn new(context: Context) },
        is_instance_of = { view: View, text: TextView },
    }

    // Окно.
    Runnable => "java.lang.Runnable" {}
    Looper => "android.os.Looper" { methods { static fn get_main_looper() -> Looper } }
    Handler => "android.os.Handler" {
        constructors { fn new(looper: Looper) },
        methods { fn post(task: Runnable) -> bool },
    }
    Context => "android.content.Context" {
        methods {
            fn get_system_service(name: JString) -> JObject,
            fn get_package_name() -> JString,
            fn get_package_manager() -> PackageManager,
            fn get_application_context() -> Context,
            fn get_content_resolver() -> ContentResolver,
            fn get_resources() -> Resources,
            fn get_files_dir() -> JFile,
            fn check_self_permission(name: JString) -> jint,
            fn start_activity(intent: Intent),
            fn start_activity_with { sig = (intent: Intent, options: Bundle), name = "startActivity" },
            fn start_foreground_service(intent: Intent) -> ComponentName,
            fn stop_service(intent: Intent) -> bool,
        },
    }
    Activity => "android.app.Activity" {
        methods {
            fn get_window() -> Window,
            fn move_task_to_back(any: bool) -> bool,
            fn finish(),
            fn finish_and_remove_task(),
            fn is_finishing() -> bool,
            fn is_destroyed() -> bool,
            fn request_permissions(names: [JString], code: jint),
            fn should_show_request_permission_rationale(name: JString) -> bool,
            fn add_content_view(view: View, params: LayoutParams),
        },
        is_instance_of = { context: Context },
    }
    Window => "android.view.Window" {
        methods {
            fn get_decor_view() -> View,
            fn add_flags(flags: jint),
            fn clear_flags(flags: jint),
            fn get_attributes() -> WindowParams,
            fn set_attributes(params: WindowParams),
        },
    }
    WindowParams => "android.view.WindowManager$LayoutParams" { fields { cutout_mode { sig = jint, name = "layoutInDisplayCutoutMode" } } }
    LayoutParams => "android.view.ViewGroup$LayoutParams" { constructors { fn new(width: jint, height: jint) } }
    IBinder => "android.os.IBinder" {}
    InsetsListener => "android.view.View$OnApplyWindowInsetsListener" {}
    View => "android.view.View" {
        methods {
            fn request_apply_insets(),
            fn set_on_apply_window_insets_listener(listener: InsetsListener),
            fn perform_haptic_feedback(kind: jint) -> bool,
            fn get_system_ui_visibility() -> jint,
            fn set_system_ui_visibility(flags: jint),
            fn set_alpha(alpha: jfloat),
            fn set_padding(left: jint, top: jint, right: jint, bottom: jint),
            fn set_visibility(visibility: jint),
            fn set_focusable(on: bool),
            fn set_focusable_in_touch_mode(on: bool),
            fn set_clickable(on: bool),
            fn set_important_for_autofill(mode: jint),
            fn request_focus() -> bool,
            fn clear_focus(),
            fn has_focus() -> bool,
            fn get_window_token() -> IBinder,
            fn dispatch_key_event(event: KeyEvent) -> bool,
            fn on_create_input_connection(info: EditorInfo) -> Connection,
        },
    }
    WindowInsets => "android.view.WindowInsets" {
        methods {
            fn get_system_window_inset_top() -> jint,
            fn get_system_window_inset_bottom() -> jint,
            fn get_stable_inset_bottom() -> jint,
        },
    }
    KeyEvent => "android.view.KeyEvent" {
        methods {
            fn get_key_code() -> jint,
            fn get_action() -> jint,
            fn get_repeat_count() -> jint,
            fn get_scan_code() -> jint,
            fn get_meta_state() -> jint,
            fn get_unicode_char(meta: jint) -> jint,
            fn is_canceled() -> bool,
            fn is_ctrl_pressed() -> bool,
            fn is_alt_pressed() -> bool,
            fn is_shift_pressed() -> bool,
            fn has_no_modifiers() -> bool,
        },
    }
    Toast => "android.widget.Toast" {
        methods {
            static fn make_text(context: Context, text: JCharSequence, duration: jint) -> Toast,
            fn show(),
        },
    }
    AccessibilityManager => "android.view.accessibility.AccessibilityManager" {
        methods { fn add_accessibility_state_change_listener(listener: A11yListener) -> bool },
    }
    A11yListener => "android.view.accessibility.AccessibilityManager$AccessibilityStateChangeListener" {}

    // Android 11 и новее.
    View30 => "android.view.View" { methods { fn get_window_insets_controller() -> InsetsController } }
    InsetsController => "android.view.WindowInsetsController" {
        methods {
            fn set_system_bars_behavior(behavior: jint),
            fn hide(types: jint),
            fn show(types: jint),
        },
    }
    WindowInsets30 => "android.view.WindowInsets" {
        methods {
            fn get_insets(types: jint) -> Insets,
            fn get_display_cutout() -> Cutout,
        },
    }
    WindowInsets31 => "android.view.WindowInsets" { methods { fn get_rounded_corner(position: jint) -> RoundedCorner } }
    RoundedCorner => "android.view.RoundedCorner" { methods { fn get_radius() -> jint } }
    Cutout => "android.view.DisplayCutout" { methods { fn get_bounding_rect_top() -> Rect } }
    InsetsType => "android.view.WindowInsets$Type" {
        methods {
            static fn system_bars() -> jint,
            static fn status_bars() -> jint,
            static fn navigation_bars() -> jint,
            static fn display_cutout() -> jint,
            static fn ime() -> jint,
        },
    }
    Insets => "android.graphics.Insets" { fields { left: jint, top: jint, right: jint, bottom: jint } }

    // Клавиатура.
    EditorInfo => "android.view.inputmethod.EditorInfo" { constructors { fn new() } }
    Connection => "android.view.inputmethod.InputConnection" {}
    TextView => "android.widget.TextView" {
        methods {
            fn set_single_line(on: bool),
            fn set_input_type(kind: jint),
            fn set_ime_options(options: jint),
            fn set_text(text: JCharSequence),
            fn length() -> jint,
            fn get_selection_start() -> jint,
            fn get_selection_end() -> jint,
            fn begin_batch_edit(),
            fn end_batch_edit(),
            fn on_text_context_menu_item(id: jint) -> bool,
        },
    }
    EditText => "android.widget.EditText" {
        methods {
            fn get_text() -> Editable,
            fn set_selection(index: jint),
            fn set_selection_range { sig = (start: jint, stop: jint), name = "setSelection" },
        },
    }
    Editable => "android.text.Editable" {
        methods { fn clear() },
        is_instance_of = { spannable: Spannable, chars: JCharSequence },
    }
    Spannable => "android.text.Spannable" {}
    InputConnection => "android.view.inputmethod.BaseInputConnection" {
        methods { static fn get_composing_span_start(text: Spannable) -> jint },
    }
    InputMethodManager => "android.view.inputmethod.InputMethodManager" {
        methods {
            fn restart_input(view: View),
            fn show_soft_input(view: View, flags: jint) -> bool,
            fn hide_soft_input_from_window(token: IBinder, flags: jint) -> bool,
        },
    }

    // Служба.
    Service => "android.app.Service" {
        methods {
            fn start_foreground(id: jint, notification: Notification),
            fn stop_foreground(flags: jint),
            fn stop_self(),
        },
        is_instance_of = { context: Context },
    }
    Resources => "android.content.res.Resources" {
        methods { fn get_identifier(name: JString, kind: JString, package: JString) -> jint },
    }
    NotificationManager => "android.app.NotificationManager" {
        methods {
            fn create_notification_channel(channel: NotificationChannel),
            fn notify(id: jint, notification: Notification),
        },
    }
    NotificationChannel => "android.app.NotificationChannel" {
        constructors { fn new(id: JString, name: JCharSequence, importance: jint) },
        methods {
            fn set_description(text: JString),
            fn set_show_badge(on: bool),
        },
    }
    Notification => "android.app.Notification" {}
    NotificationBuilder => "android.app.Notification$Builder" {
        constructors { fn new(context: Context, channel: JString) },
        methods {
            fn set_content_title(text: JCharSequence) -> NotificationBuilder,
            fn set_content_text(text: JCharSequence) -> NotificationBuilder,
            fn set_small_icon(id: jint) -> NotificationBuilder,
            fn set_color(color: jint) -> NotificationBuilder,
            fn set_ongoing(on: bool) -> NotificationBuilder,
            fn set_show_when(on: bool) -> NotificationBuilder,
            fn set_content_intent(intent: PendingIntent) -> NotificationBuilder,
            fn add_action(action: NotificationAction) -> NotificationBuilder,
            fn build() -> Notification,
        },
    }
    NotificationAction => "android.app.Notification$Action" {}
    ActionBuilder => "android.app.Notification$Action$Builder" {
        constructors { fn new(icon: Icon, title: JCharSequence, intent: PendingIntent) },
        methods { fn build() -> NotificationAction },
    }
    Icon => "android.graphics.drawable.Icon" {
        methods { static fn create_with_resource(context: Context, id: jint) -> Icon },
    }
    PendingIntent => "android.app.PendingIntent" {
        methods {
            static fn get_activity(context: Context, request: jint, intent: Intent, flags: jint) -> PendingIntent,
            static fn get_service(context: Context, request: jint, intent: Intent, flags: jint) -> PendingIntent,
        },
    }
    PowerManager => "android.os.PowerManager" {
        methods {
            fn new_wake_lock(level: jint, tag: JString) -> WakeLock,
            fn is_ignoring_battery_optimizations(package: JString) -> bool,
        },
    }
    TrafficStats => "android.net.TrafficStats" {
        methods {
            static fn get_total_rx_bytes() -> jlong,
            static fn get_total_tx_bytes() -> jlong,
        },
    }
    WakeLock => "android.os.PowerManager$WakeLock" {
        methods {
            fn set_reference_counted(on: bool),
            fn acquire(),
            fn release(),
        },
    }
    WifiManager => "android.net.wifi.WifiManager" {
        methods { fn create_wifi_lock(mode: jint, tag: JString) -> WifiLock },
    }
    WifiLock => "android.net.wifi.WifiManager$WifiLock" {
        methods {
            fn set_reference_counted(on: bool),
            fn acquire(),
            fn release(),
        },
    }

    // Буфер обмена, ссылки, чужие и свои файлы.
    ComponentName => "android.content.ComponentName" {
        constructors { fn new(package: JString, class: JString) },
        is_instance_of = { parcelable: Parcelable },
    }
    Bundle => "android.os.Bundle" { methods { fn put_int(key: JString, value: jint) } }
    ActivityOptions => "android.app.ActivityOptions" {
        methods {
            static fn make_basic() -> ActivityOptions,
            fn set_launch_bounds(bounds: Rect) -> ActivityOptions,
            fn to_bundle() -> Bundle,
        },
    }
    Rect => "android.graphics.Rect" {
        constructors { fn new(left: jint, top: jint, right: jint, bottom: jint) },
        fields { left: jint, right: jint, bottom: jint },
    }
    NsdManager => "android.net.nsd.NsdManager" {
        methods {
            fn discover_services(kind: JString, protocol: jint, listener: DiscoveryListener),
            fn stop_service_discovery(listener: DiscoveryListener),
            fn resolve_service(info: NsdServiceInfo, listener: ResolveListener),
        },
    }
    DiscoveryListener => "android.net.nsd.NsdManager$DiscoveryListener" {}
    ResolveListener => "android.net.nsd.NsdManager$ResolveListener" {}
    NsdServiceInfo => "android.net.nsd.NsdServiceInfo" {
        methods {
            fn get_service_type() -> JString,
            fn get_host() -> InetAddress,
            fn get_port() -> jint,
        },
    }
    InetAddress => "java.net.InetAddress" { methods { fn get_host_address() -> JString } }
    Parcelable => "android.os.Parcelable" {}
    ArrayList => "java.util.ArrayList" {
        methods {
            fn size() -> jint,
            fn get(index: jint) -> JObject,
        },
    }
    JFile => "java.io.File" { methods { fn get_absolute_path() -> JString } }
    Intent => "android.content.Intent" {
        constructors {
            fn new(),
            fn with_action(action: JString),
        },
        methods {
            fn get_action() -> JString,
            fn set_action(action: JString) -> Intent,
            fn set_class_name(context: Context, class: JString) -> Intent,
            fn add_flags(flags: jint) -> Intent,
            fn set_package(name: JString) -> Intent,
            fn get_data() -> Uri,
            fn set_data(uri: Uri) -> Intent,
            fn set_type(kind: JString) -> Intent,
            fn set_data_and_type(uri: Uri, kind: JString) -> Intent,
            fn set_clip_data(clip: ClipData),
            fn get_string_extra(name: JString) -> JString,
            fn get_char_sequence_extra(name: JString) -> JCharSequence,
            fn get_boolean_extra(name: JString, default: bool) -> bool,
            fn get_parcelable_extra(name: JString) -> Parcelable,
            fn get_parcelable_array_list_extra(name: JString) -> ArrayList,
            fn put_string { sig = (name: JString, value: JString) -> Intent, name = "putExtra" },
            fn put_parcelable { sig = (name: JString, value: Parcelable) -> Intent, name = "putExtra" },
            static fn create_chooser(target: Intent, title: JCharSequence) -> Intent,
        },
    }
    Uri => "android.net.Uri" {
        methods {
            static fn parse(text: JString) -> Uri,
            fn get_scheme() -> JString,
            fn get_authority() -> JString,
        },
        is_instance_of = { parcelable: Parcelable },
    }
    UriBuilder => "android.net.Uri$Builder" {
        constructors { fn new() },
        methods {
            fn scheme(scheme: JString) -> UriBuilder,
            fn authority(authority: JString) -> UriBuilder,
            fn path(path: JString) -> UriBuilder,
            fn build() -> Uri,
        },
    }
    ContentResolver => "android.content.ContentResolver" {
        methods {
            fn get_type(uri: Uri) -> JString,
            fn open_input_stream(uri: Uri) -> InputStream,
            fn query(uri: Uri, columns: [JString], filter: JString, args: [JString], order: JString) -> Cursor,
        },
    }
    Cursor => "android.database.Cursor" {
        methods {
            fn move_to_first() -> bool,
            fn get_string(column: jint) -> JString,
            fn close(),
        },
    }
    InputStream => "java.io.InputStream" {
        methods {
            fn read(buffer: [jbyte]) -> jint,
            fn close(),
        },
    }
    Url => "java.net.URL" {
        constructors { fn new(text: JString) },
        methods { fn open_connection() -> UrlConnection },
    }
    UrlConnection => "java.net.URLConnection" {}
    HttpConnection => "java.net.HttpURLConnection" {
        methods {
            fn set_request_property(name: JString, value: JString),
            fn set_connect_timeout(ms: jint),
            fn set_read_timeout(ms: jint),
            fn get_response_code() -> jint,
            fn get_input_stream() -> InputStream,
            fn disconnect(),
        },
    }
    ClipData => "android.content.ClipData" {
        methods {
            static fn new_plain_text(label: JCharSequence, text: JCharSequence) -> ClipData,
            static fn new_raw_uri(label: JCharSequence, uri: Uri) -> ClipData,
            fn get_item_count() -> jint,
            fn get_item_at(index: jint) -> ClipItem,
        },
    }
    ClipItem => "android.content.ClipData$Item" {
        methods { fn coerce_to_text(context: Context) -> JCharSequence },
    }
    ClipboardManager => "android.content.ClipboardManager" {
        methods {
            fn get_primary_clip() -> ClipData,
            fn set_primary_clip(clip: ClipData),
        },
    }
    Vibrator => "android.os.Vibrator" { methods { fn vibrate(effect: VibrationEffect) } }
    VibrationEffect => "android.os.VibrationEffect" {
        methods { static fn create_one_shot(ms: jlong, amplitude: jint) -> VibrationEffect },
    }
    PackageManager => "android.content.pm.PackageManager" {
        methods { fn get_package_info(name: JString, flags: jint) -> PackageInfo },
    }
    PackageInfo => "android.content.pm.PackageInfo" {
        fields {
            application_info { sig = ApplicationInfo, name = "applicationInfo" },
            version_name { sig = JString, name = "versionName" },
        },
        methods { fn get_long_version_code() -> jlong },
    }
    ApplicationInfo => "android.content.pm.ApplicationInfo" {
        fields {
            uid: jint,
            flags: jint,
            enabled: bool,
            target_sdk { sig = jint, name = "targetSdkVersion" },
            source_dir { sig = JString, name = "sourceDir" },
            data_dir { sig = JString, name = "dataDir" },
        },
    }
    Version => "android.os.Build$VERSION" { fields { static sdk { sig = jint, name = "SDK_INT" } } }
}

pub(crate) fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(|e| e.into_inner())
}

/// Вход из Java. Ошибка или паника не роняют приложение: событие достаётся Android.
fn on<'l>(env: &mut Env<'l>, _: JClass<'l>, event: JString<'l>, this: JObject<'l>, arg: JObject<'l>, number: i32) -> Result<bool> {
    // Из потоков Rust классы приложения не найти, поэтому они запоминаются при первом событии.
    RustAPI::get(env, &LoaderContext::None)?;
    let name = event.try_to_string(env)?;
    Ok(attempt(env, &name, |env| crate::on_event(env, &name, &this, &arg, number)).unwrap_or(false))
}

fn run_task<'l>(env: &mut Env<'l>, _: JClass<'l>, id: jlong) -> Result<()> {
    let task = lock(&TASKS).remove(&id);
    if let Some(task) = task {
        attempt(env, "задача главного потока", task);
    }
    Ok(())
}

/// Выполняет вызовы Android. Ошибку пишет в журнал и убирает исключение,
/// временные ссылки освобождает сразу: потоки сеансов живут долго.
pub fn attempt<R>(env: &mut Env, what: &str, f: impl FnOnce(&mut Env) -> Result<R>) -> Option<R> {
    match env.with_local_frame(32, f) {
        Ok(value) => Some(value),
        Err(e) => {
            if env.exception_check() {
                env.exception_describe();
                env.exception_clear();
            }
            log::warn!("{what}: {e}");
            None
        }
    }
}

/// [`attempt`] из любого потока. `None`, если Java ещё нет: так бывает в тестах.
pub fn with_env<R>(what: &str, f: impl FnOnce(&mut Env) -> Result<R>) -> Option<R> {
    let vm = JavaVM::singleton().ok()?;
    vm.attach_current_thread(|env| Ok::<_, jni::errors::Error>(attempt(env, what, f))).ok()?
}

type Task = Box<dyn FnOnce(&mut Env) -> Result<()> + Send>;
static TASKS: LazyLock<Mutex<HashMap<i64, Task>>> = LazyLock::new(Default::default);
static NEXT: AtomicI64 = AtomicI64::new(1);

/// Выполняет задачу в главном потоке Android, задачи идут по порядку.
pub fn on_main(task: impl FnOnce(&mut Env) -> Result<()> + Send + 'static) {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    lock(&TASKS).insert(id, Box::new(task));
    let posted = with_env("Handler.post", |env| {
        let looper = Looper::get_main_looper(env)?;
        let task = Rust::new(env, id)?;
        Handler::new(env, looper)?.post(env, task)
    });
    if posted != Some(true) {
        lock(&TASKS).remove(&id);
    }
}

/// `toString()`, а для `null` — `None`.
pub fn text<'a>(env: &mut Env, value: impl AsRef<JObject<'a>>) -> Result<Option<String>> {
    if value.as_ref().is_null() {
        return Ok(None);
    }
    let value = env.call_method(value.as_ref(), jni::jni_str!("toString"), jni::jni_sig!(() -> JString), &[])?.l()?;
    env.cast_local::<JString>(value)?.try_to_string(env).map(Some)
}

/// Системная служба по имени.
pub fn service<'a, T: Reference>(env: &mut Env<'a>, context: &Context, name: &str) -> Result<T::Kind<'a>> {
    let name = JString::new(env, name)?;
    let service = context.get_system_service(env, name)?;
    env.cast_local::<T>(service)
}

/// Android 11 и новее: новое управление панелями и клавиатурой.
pub fn android_11(env: &mut Env) -> Result<bool> {
    Ok(Version::sdk(env)? >= 30)
}
/// Android 12 и новее: известны закругления экрана.
pub fn android_12(env: &mut Env) -> Result<bool> {
    Ok(Version::sdk(env)? >= 31)
}
