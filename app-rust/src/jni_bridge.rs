//! Окно терминала: что Android сообщает о нём и о чём просит его приложение.
use crate::i18n::tr;
use crate::{
    android, editor, intake,
    java::{self, lock, on_main, with_env, Activity, Context, Insets, InsetsType, KeyEvent, Toast, View30, WindowInsets, WindowInsets30, WindowInsets31},
    keys, service,
};
use jni::{
    errors::Result,
    objects::{JCharSequence, JObject, JObjectArray, JString},
    refs::Global,
    Env,
};
use std::sync::{
    atomic::{AtomicBool, AtomicI32, Ordering},
    Arc, LazyLock, Mutex, OnceLock,
};

pub const CLASS: &str = "dev.gpui.mobile.TerminalActivity";

/// Виды действий, кроме 0 (выход) и 1 (пауза).
pub const SHARED: i32 = 2;
pub const RELOAD: i32 = 3;
pub const STORAGE: i32 = 4;

const READ_STORAGE: &str = "android.permission.READ_EXTERNAL_STORAGE";
const WRITE_STORAGE: &str = "android.permission.WRITE_EXTERNAL_STORAGE";
const STORAGE_REQUEST: i32 = 7;

static INSET_TOP_PX: AtomicI32 = AtomicI32::new(0);
static INSET_SIDES_PX: Mutex<[i32; 2]> = Mutex::new([0; 2]);
/// Вырез камеры у верхнего края: левый и правый край и высота выреза.
static CAMERA_PX: Mutex<Option<[i32; 3]>> = Mutex::new(None);
static CORNERS_PX: Mutex<[i32; 4]> = Mutex::new([0; 4]);
static INSET_BOTTOM_PX: AtomicI32 = AtomicI32::new(0);
static INSET_IME_BOTTOM_PX: AtomicI32 = AtomicI32::new(0);

pub enum ImeEvent {
    Direct(String),
    /// Поле редактора макросов, текст и выделение в единицах UTF-16.
    Macro(i32, String, [usize; 2]),
    /// Черновик и выделение в нём.
    Draft(String, [usize; 2]),
    SendDraft(String),
}

type GlobalCallbacks = (
    Box<dyn Fn() + Send + Sync>,
    Box<dyn Fn(ImeEvent) + Send + Sync>,
    // Нажатие и вопрос, не нужно ли оно открытому окну.
    Box<dyn Fn(&keys::Key, bool) -> bool + Send + Sync>,
    Box<dyn Fn(i32) + Send + Sync>,
);

static CALLBACKS: OnceLock<Mutex<Option<GlobalCallbacks>>> = OnceLock::new();

pub fn register_callbacks(
    on_repaint: impl Fn() + Send + Sync + 'static,
    on_commit_text: impl Fn(ImeEvent) + Send + Sync + 'static,
    on_hardware_key: impl Fn(&keys::Key, bool) -> bool + Send + Sync + 'static,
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

/// Отступы слева и справа.
#[cfg(not(test))]
pub fn side_insets_px() -> [i32; 2] {
    *lock(&INSET_SIDES_PX)
}
#[cfg(test)]
thread_local!(pub static TEST_SIDES: std::cell::Cell<[i32; 2]> = const { std::cell::Cell::new([0; 2]) });
#[cfg(test)]
pub fn side_insets_px() -> [i32; 2] {
    TEST_SIDES.get()
}
/// Радиусы закруглений экрана: слева сверху и дальше по часовой стрелке. Ноль, если угол прямой или окно до него не достаёт.
#[cfg(not(test))]
pub fn corners_px() -> [i32; 4] {
    *lock(&CORNERS_PX)
}
#[cfg(test)]
thread_local!(pub static TEST_CORNERS: std::cell::Cell<[i32; 4]> = const { std::cell::Cell::new([0; 4]) });
#[cfg(test)]
pub fn corners_px() -> [i32; 4] {
    TEST_CORNERS.get()
}
pub fn camera_px() -> Option<[i32; 3]> {
    *lock(&CAMERA_PX)
}
#[cfg(test)]
pub fn set_camera_px(camera: Option<[i32; 3]>) {
    *lock(&CAMERA_PX) = camera;
}

type Window = Arc<Global<Activity<'static>>>;

/// Последнее созданное окно. Прошлое может закрыться уже после появления нового.
static WINDOW: Mutex<Option<Window>> = Mutex::new(None);
static HELD: LazyLock<Mutex<keys::Held>> = LazyLock::new(Default::default);
/// Текст из «Поделиться» ждёт здесь: окно и оболочка могут быть ещё не готовы.
static SHARED_TEXT: Mutex<String> = Mutex::new(String::new());
/// Пользователь вышел насовсем. Новое окно это отменяет.
static EXITING: AtomicBool = AtomicBool::new(false);

fn window() -> Option<Window> {
    lock(&WINDOW).clone()
}

fn is_current(env: &mut Env, this: &JObject) -> Result<bool> {
    window().map_or(Ok(false), |act| env.is_same_object(&**act, this))
}

/// Вызовы Android с окном приложения из любого потока.
pub(crate) fn with_activity<R>(what: &str, f: impl FnOnce(&mut Env, &Activity) -> Result<R>) -> Option<R> {
    let _p = crate::prof::scope("jni.call");
    let act = window()?;
    with_env(what, |env| f(env, &act))
}

/// То же в главном потоке: окно, поля ввода и диалоги можно трогать только там.
fn on_window(f: impl FnOnce(&mut Env, &Activity) -> Result<()> + Send + 'static) {
    let Some(act) = window() else { return };
    on_main(move |env| if is_current(env, &act)? { f(env, &act) } else { Ok(()) });
}

/// Всё, о чём сообщает Java. `true`, если Android больше ничего делать не должен.
pub fn event(env: &mut Env, name: &str, this: &JObject, arg: &JObject, number: i32) -> Result<bool> {
    match name {
        "create" => {
            let act = env.new_cast_global_ref::<Activity>(this)?;
            *lock(&WINDOW) = Some(Arc::new(act));
            EXITING.store(false, Ordering::SeqCst);
            editor::forget();
        }
        "created" => created(env, &*env.as_cast::<Activity>(this)?)?,
        "resume" => {
            let act = env.new_cast_global_ref::<Activity>(this)?;
            act.get_window(env)?.get_decor_view(env)?.request_apply_insets(env)?;
            *lock(&WINDOW) = Some(Arc::new(act));
        }
        // Повтор макросов останавливается, даже если Android отменил жест уже за экраном.
        "pause" => service_action(1),
        "destroy" => {
            if is_current(env, this)? {
                *lock(&WINDOW) = None;
                editor::forget();
            }
            if window().is_none() {
                end_process();
            }
        }
        "permissions" if number == STORAGE_REQUEST => storage_answer(env, &*env.as_cast::<Activity>(this)?)?,
        "key" => return key(env, &*env.as_cast::<KeyEvent>(arg)?),
        "insets" => insets(env, arg)?,
        "accessibility" => gpui_mobile::android::jni::a11y_clients_changed(number != 0),
        "service" => {
            if service::command(env, this, arg)? {
                service_action(0);
                exit();
            }
        }
        "service gone" => service::gone(env, this)?,
        "share" => intake::share(env, this, arg, number != 0)?,
        "receive" => intake::receive(env, this, arg)?,
        name if name.starts_with("nsd ") => crate::wifi_adb::event(env, name, arg, number)?,
        _ => {
            let act = window();
            return editor::event(env, act.as_ref().map(|act| &***act), name, this, arg, number);
        }
    }
    Ok(true)
}

fn created(env: &mut Env, act: &Activity) -> Result<()> {
    java::attempt(env, "запуск службы", |env| service::start(env, &act.as_context()));
    gpui_mobile::android::jni::set_keyboard_handler(|request| {
        use gpui_mobile::android::jni::KeyboardRequest;
        let request = match request {
            KeyboardRequest::Show(_) => editor::Keyboard::Show,
            KeyboardRequest::Hide => editor::Keyboard::Hide,
            KeyboardRequest::Reset => editor::Keyboard::Reset,
        };
        on_window(|env, act| editor::keyboard(env, act, request));
    });
    let listener = java::Rust::new(env, 0)?;
    let decor = act.get_window(env)?.get_decor_view(env)?;
    decor.set_on_apply_window_insets_listener(env, listener.as_insets_listener())?;
    decor.request_apply_insets(env)?;
    // Одного слушателя хватает на весь процесс, окно он не удерживает.
    static LISTENING: AtomicBool = AtomicBool::new(false);
    if !LISTENING.swap(true, Ordering::SeqCst) {
        let manager = java::service::<java::AccessibilityManager>(env, &act.as_context(), "accessibility")?;
        manager.add_accessibility_state_change_listener(env, listener.as_a11y_listener())?;
    }
    Ok(())
}

fn key(env: &mut Env, event: &KeyEvent) -> Result<bool> {
    const SHIFT: i32 = 0x1;
    const RIGHT_ALT: i32 = 0x20;
    const CAPS: i32 = 0x10_0000;
    const NUM: i32 = 0x20_0000;
    let (ctrl, mut alt, shift) = (event.is_ctrl_pressed(env)?, event.is_alt_pressed(env)?, event.is_shift_pressed(env)?);
    let meta = event.get_meta_state(env)?;
    let mut unicode = event.get_unicode_char(env, meta & (SHIFT | NUM))?;
    if meta & RIGHT_ALT != 0 && !ctrl {
        // Правый Alt во многих раскладках набирает символы, например €.
        let third = event.get_unicode_char(env, meta)?;
        if third != 0 && third != unicode {
            (unicode, alt) = (third, false);
        }
    }
    let key = keys::Key {
        code: event.get_key_code(env)?,
        action: event.get_action(env)?,
        repeat: event.get_repeat_count(env)?,
        cancelled: event.is_canceled(env)?,
        unicode,
        ctrl,
        alt,
        shift,
        scan: event.get_scan_code(env)?.try_into().unwrap_or(0),
        caps: meta & CAPS != 0,
        num: meta & NUM != 0,
    };
    if key.code != keys::BACK && !(ctrl && alt) {
        if let Some(draft) = editor::focused_draft(env)? {
            let delete = matches!(key.code, keys::BACKSPACE | keys::FORWARD_DELETE);
            if delete {
                draft.as_view().dispatch_key_event(env, event)?;
            }
            return Ok(delete);
        }
    }
    if key.scan != 0 && key.code != keys::BACK && callback(&key, true) {
        return Ok(true);
    }
    // Окну Caps Lock передаётся отдельно, а терминалу — уже большими буквами.
    let mut key = key;
    if key.caps && !ctrl && !alt && key.typed().is_some_and(char::is_alphabetic) {
        key.unicode = event.get_unicode_char(env, meta & (SHIFT | CAPS))?;
    }
    Ok(lock(&HELD).event(key, |key| {
        let handled = hardware_key(key);
        if !handled && key.code == keys::BACK {
            leave();
        }
        handled
    }))
}

fn callback(key: &keys::Key, window: bool) -> bool {
    CALLBACKS.get().is_some_and(|slot| lock(slot).as_ref().is_some_and(|c| c.2(key, window)))
}

fn hardware_key(key: keys::Key) -> bool {
    let handled = callback(&key, false);
    if handled {
        gpui_mobile::mark_text_input_dirty();
    }
    handled
}

/// Набранное на клавиатуре Android.
pub fn commit(event: ImeEvent) {
    if let Some(slot) = CALLBACKS.get() {
        if let Some(callbacks) = lock(slot).as_ref() {
            callbacks.1(event);
        }
    }
    gpui_mobile::mark_text_input_dirty();
}

pub fn service_action(kind: i32) {
    if let Some(slot) = CALLBACKS.get() {
        if let Some(callbacks) = lock(slot).as_ref() {
            callbacks.3(kind);
        }
    }
    gpui_mobile::mark_text_input_dirty();
}

fn insets(env: &mut Env, insets: &JObject) -> Result<()> {
    if insets.is_null() {
        return Ok(());
    }
    let (mut sides, mut camera, mut corners) = ([0; 2], None, [0; 4]);
    if java::android_12(env)? {
        let insets = env.as_cast::<WindowInsets31>(insets)?;
        for (position, radius) in (0..).zip(&mut corners) {
            let corner = insets.get_rounded_corner(env, position)?;
            if !corner.is_null() {
                *radius = corner.get_radius(env)?.max(0);
            }
        }
    }
    let (top, bottom, ime) = if java::android_11(env)? {
        let insets = env.as_cast::<WindowInsets30>(insets)?;
        let cutout = insets.get_display_cutout(env)?;
        if !cutout.is_null() {
            let hole = cutout.get_bounding_rect_top(env)?;
            let edges = [hole.left(env)?, hole.right(env)?];
            let kind = InsetsType::display_cutout(env)?;
            let height = insets.get_insets(env, kind)?.top(env)?;
            camera = (edges[1] > edges[0] && height > 0).then_some([edges[0], edges[1], height]);
        }
        // Вырез камеры нужен отдельно: в полном экране строки состояния нет.
        let (bars, ime) = (InsetsType::system_bars(env)? | InsetsType::display_cutout(env)?, InsetsType::ime(env)?);
        let (bars, ime): (Insets, Insets) = (insets.get_insets(env, bars)?, insets.get_insets(env, ime)?);
        sides = [bars.left(env)?.max(0), bars.right(env)?.max(0)];
        (bars.top(env)?, bars.bottom(env)?, ime.bottom(env)?)
    } else {
        let insets = env.as_cast::<WindowInsets>(insets)?;
        // Спрятанные кнопки навигации места не занимают, хотя `stable` их помнит.
        let all = insets.get_system_window_inset_bottom(env)?;
        let bars = insets.get_stable_inset_bottom(env)?.min(all);
        (insets.get_system_window_inset_top(env)?, bars, all - bars)
    };
    let new = (top.max(0), bottom.max(0), ime.max(0));
    let old = (
        INSET_TOP_PX.swap(new.0, Ordering::Relaxed),
        INSET_BOTTOM_PX.swap(new.1, Ordering::Relaxed),
        INSET_IME_BOTTOM_PX.swap(new.2, Ordering::Relaxed),
    );
    let turned = std::mem::replace(&mut *lock(&INSET_SIDES_PX), sides) != sides;
    let moved = std::mem::replace(&mut *lock(&CAMERA_PX), camera) != camera;
    let round = std::mem::replace(&mut *lock(&CORNERS_PX), corners) != corners;
    if old != new || turned || moved || round {
        if let Some(slot) = CALLBACKS.get() {
            if let Some(callbacks) = lock(slot).as_ref() {
                callbacks.0();
            }
        }
        gpui_mobile::mark_text_input_dirty();
    }
    Ok(())
}

/// Ставит курсор или выделяет, единицы UTF-16.
pub fn select_draft(start: usize, end: usize) {
    on_window(move |env, _| editor::select(env, start, end));
}

/// Пункт меню правки: `android.R.id`.
pub fn draft_menu(item: i32) {
    on_window(move |env, _| editor::menu(env, item));
}

/// `None` возвращает ввод терминалу.
pub fn set_draft(text: Option<&str>) {
    set_editor(text, editor::DRAFT, false);
}

pub fn set_editor(text: Option<&str>, token: i32, multiline: bool) {
    let text = text.map(str::to_string);
    on_window(move |env, act| editor::set(env, act, text.as_deref(), token, multiline));
}

/// Отклик пальцу: `0` — нажатие, `1` — долгое нажатие, `2` — вибрация звонка.
pub fn haptic(kind: i32) {
    if kind == 2 {
        return android::vibrate(40);
    }
    let feedback = if kind == 1 { 0 } else { 3 }; // LONG_PRESS, KEYBOARD_TAP
    on_window(move |env, act| act.get_window(env)?.get_decor_view(env)?.perform_haptic_feedback(env, feedback).map(drop));
}

pub use service::{toggle_wake_lock, update as update_service_notification};

/// Откладывает текст для строки ввода.
pub fn share(text: &str) {
    lock(&SHARED_TEXT).push_str(text);
    service_action(SHARED);
}

/// Текст, который прислали через «Поделиться».
pub fn take_shared() -> String {
    std::mem::take(&mut lock(&SHARED_TEXT))
}

/// Через главный поток: `AndroidApp::set_window_flags` ждёт блокировку, которую держит цикл событий.
pub fn set_keep_screen_on(on: bool) {
    const KEEP_SCREEN_ON: i32 = 128;
    on_window(move |env, act| {
        let window = act.get_window(env)?;
        if on { window.add_flags(env, KEEP_SCREEN_ON) } else { window.clear_flags(env, KEEP_SCREEN_ON) }
    });
}

/// Сворачивает приложение: окно и сеансы остаются.
pub fn leave() {
    on_window(|env, act| act.move_task_to_back(env, true).map(drop));
}

/// Показывает или прячет строку состояния и кнопки навигации. Спрятанные ненадолго открывает свайп от края.
pub fn set_bars(status: bool, nav: bool) {
    const STICKY: i32 = 0x1000; // IMMERSIVE_STICKY
    const HIDE_STATUS: i32 = 4; // FULLSCREEN
    const HIDE_NAV: i32 = 2; // HIDE_NAVIGATION
    on_window(move |env, act| {
        let window = act.get_window(env)?;
        let decor = window.get_decor_view(env)?;
        if java::android_11(env)? {
            // Без строки состояния окно занимает и вырез камеры, иначе Android оставит там чёрную полосу.
            let params = window.get_attributes(env)?;
            let mode = if status { 0 } else { 1 }; // DEFAULT, SHORT_EDGES
            if params.cutout_mode(env)? != mode {
                params.set_cutout_mode(env, mode)?;
                window.set_attributes(env, &params)?;
            }
            let bars = env.as_cast::<View30>(&decor)?.get_window_insets_controller(env)?;
            if bars.is_null() {
                return Ok(());
            }
            bars.set_system_bars_behavior(env, 2)?; // SHOW_TRANSIENT_BARS_BY_SWIPE
            for (on, kind) in [(status, InsetsType::status_bars(env)?), (nav, InsetsType::navigation_bars(env)?)] {
                if on { bars.show(env, kind)? } else { bars.hide(env, kind)? }
            }
        } else {
            let now = decor.get_system_ui_visibility(env)? & !(STICKY | HIDE_STATUS | HIDE_NAV);
            let hide = if status { 0 } else { STICKY | HIDE_STATUS } | if nav { 0 } else { STICKY | HIDE_NAV };
            decor.set_system_ui_visibility(env, now | hide)?;
        }
        decor.request_apply_insets(env)
    });
}

/// Сообщение внизу экрана. Только главный поток.
pub fn show_toast(env: &mut Env, context: &Context, text: &str, long: bool) -> Result<()> {
    let text = JString::new(env, text)?;
    Toast::make_text(env, context, env.as_cast::<JCharSequence>(&text)?, i32::from(long))?.show(env)
}

/// Короткое сообщение внизу экрана.
pub fn toast(text: &str) {
    let text = text.to_string();
    on_window(move |env, act| show_toast(env, &act.as_context(), &text, true));
}

fn storage_granted(env: &mut Env, act: &Activity) -> Result<bool> {
    let name = JString::new(env, WRITE_STORAGE)?;
    Ok(act.as_context().check_self_permission(env, name)? == 0)
}

/// Спрашивает доступ к памяти телефона. Ответ придёт действием [`STORAGE`].
pub fn request_storage() {
    on_window(|env, act| {
        if storage_granted(env, act)? {
            service_action(STORAGE);
            return Ok(());
        }
        let (read, write) = (JString::new(env, READ_STORAGE)?, JString::new(env, WRITE_STORAGE)?);
        let names = JObjectArray::<JString>::new(env, 2, &read)?;
        names.set_element(env, 1, &write)?;
        act.request_permissions(env, &names, STORAGE_REQUEST)
    });
}

fn storage_answer(env: &mut Env, act: &Activity) -> Result<()> {
    let name = JString::new(env, WRITE_STORAGE)?;
    if storage_granted(env, act)? {
        service_action(STORAGE);
    } else if !act.should_show_request_permission_rationale(env, name)? {
        // После двух отказов Android больше не показывает вопрос.
        show_toast(env, &act.as_context(), tr("Включите доступ к файлам в разрешениях приложения", "Allow file access in the app permissions"), true)?;
        let package = act.as_context().get_package_name(env)?.try_to_string(env)?;
        android::start(env, act, "android.settings.APPLICATION_DETAILS_SETTINGS", Some(&format!("package:{package}")))?;
    }
    Ok(())
}

pub fn request_shutdown() {
    service::stop();
    exit();
}

/// Закрывает окно, а затем процесс: следующий запуск начнётся с чистого листа.
fn exit() {
    EXITING.store(true, Ordering::SeqCst);
    on_main(|env| {
        let Some(act) = window() else {
            end_process();
            return Ok(());
        };
        if EXITING.load(Ordering::SeqCst) && !act.is_finishing(env)? && !act.is_destroyed(env)? {
            act.finish_and_remove_task(env)?;
        }
        Ok(())
    });
}

fn end_process() {
    if EXITING.load(Ordering::SeqCst) {
        // SAFETY: завершаем собственный процесс.
        unsafe { libc::kill(libc::getpid(), libc::SIGKILL) };
    }
}
