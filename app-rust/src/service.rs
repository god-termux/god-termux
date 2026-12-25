//! Служба, которая держит сеансы в фоне: уведомление с кнопками и «Wake lock».
use crate::java::{self, lock, text, with_env, ActionBuilder, Context, Icon, Intent, NotificationBuilder};
use crate::java::{NotificationChannel, NotificationManager, PendingIntent, PowerManager, Service, WakeLock, WifiLock, WifiManager};
use jni::{
    errors::Result,
    objects::{JCharSequence, JObject, JString},
    refs::Global,
    Env,
};
use std::sync::{Arc, Mutex};

const CLASS: &str = "dev.gpui.mobile.TerminalService";
const ID: i32 = 1337;
const CHANNEL: &str = "god_termux_rust_session";
const TITLE: &str = "god-termux (GPUI)";
const STOP: &str = "dev.godtermux.rust.STOP_SERVICE";
const WAKE_LOCK: &str = "dev.godtermux.rust.WAKE_LOCK";
const WAKE_UNLOCK: &str = "dev.godtermux.rust.WAKE_UNLOCK";

const UPDATE_CURRENT: i32 = 1 << 27;
const IMMUTABLE: i32 = 1 << 26;
const REMOVE: i32 = 1;
// android.R.drawable
const ICON_DELETE: i32 = 17301533;
const ICON_LOCKED: i32 = 17301535;
const ICON_LOCK: i32 = 17301551;

struct State {
    service: Option<Arc<Global<Service<'static>>>>,
    sessions: usize,
    /// Просили не давать процессору засыпать. Служба могла ещё не запуститься.
    wanted: bool,
    wake: Option<Global<WakeLock<'static>>>,
    wifi: Option<Global<WifiLock<'static>>>,
}

/// Вызовы отсюда не возвращаются в приложение, поэтому блокировку можно держать на всё время.
static STATE: Mutex<State> = Mutex::new(State { service: None, sessions: 1, wanted: false, wake: None, wifi: None });

pub fn start(env: &mut Env, context: &Context) -> Result<()> {
    let intent = own_intent(env, context, None)?;
    context.start_foreground_service(env, intent)?;
    Ok(())
}

fn own_intent<'a>(env: &mut Env<'a>, context: &Context, action: Option<&str>) -> Result<Intent<'a>> {
    let (intent, class) = (Intent::new(env)?, JString::new(env, CLASS)?);
    intent.set_class_name(env, context, class)?;
    if let Some(action) = action {
        let action = JString::new(env, action)?;
        intent.set_action(env, action)?;
    }
    Ok(intent)
}

impl State {
    /// Берёт или отпускает обе блокировки сна.
    fn hold(&mut self, env: &mut Env, service: &Service) {
        if !self.wanted {
            if let Some(wake) = self.wake.take() {
                java::attempt(env, "WakeLock.release", |env| wake.release(env));
            }
            if let Some(wifi) = self.wifi.take() {
                java::attempt(env, "WifiLock.release", |env| wifi.release(env));
            }
            return;
        }
        if self.wake.is_none() {
            self.wake = java::attempt(env, "WakeLock.acquire", |env| {
                let power = java::service::<PowerManager>(env, &service.as_context(), "power")?;
                let tag = JString::new(env, "godtermux_rust:service-wakelock")?;
                let wake = power.new_wake_lock(env, 1, tag)?; // PARTIAL_WAKE_LOCK
                wake.set_reference_counted(env, false)?;
                wake.acquire(env)?;
                env.new_global_ref(&wake)
            });
        }
        if self.wifi.is_none() {
            self.wifi = java::attempt(env, "WifiLock.acquire", |env| {
                let context = service.as_context().get_application_context(env)?;
                let manager = java::service::<WifiManager>(env, &context, "wifi")?;
                let tag = JString::new(env, "godtermux_rust:wifi-wakelock")?;
                let wifi = manager.create_wifi_lock(env, 3, tag)?; // WIFI_MODE_FULL_HIGH_PERF
                wifi.set_reference_counted(env, false)?;
                wifi.acquire(env)?;
                env.new_global_ref(&wifi)
            });
        }
        self.wanted = self.wake.is_some();
    }

    /// Показывает уведомление. `first` — служба обязана сделать это сразу после запуска.
    fn show(&self, env: &mut Env, service: &Service, first: bool) {
        java::attempt(env, "уведомление", |env| {
            let context = &service.as_context();
            let manager = java::service::<NotificationManager>(env, context, "notification")?;
            let channel = JString::new(env, CHANNEL)?;
            if first {
                let name = JString::new(env, TITLE)?;
                let importance = 2; // IMPORTANCE_LOW
                let made = NotificationChannel::new(env, &channel, env.as_cast::<JCharSequence>(&name)?, importance)?;
                let about = JString::new(env, "Active terminal sessions")?;
                made.set_description(env, about)?;
                made.set_show_badge(env, false)?;
                manager.create_notification_channel(env, made)?;
            }

            let held = self.wake.is_some();
            let (class, flags) = (JString::new(env, crate::jni_bridge::CLASS)?, UPDATE_CURRENT | IMMUTABLE);
            let window = Intent::new(env)?;
            window.set_class_name(env, context, class)?;
            window.add_flags(env, 1 << 28 | 1 << 29)?; // NEW_TASK, SINGLE_TOP
            let window = PendingIntent::get_activity(env, context, 0, window, flags)?;

            let title = JString::new(env, TITLE)?;
            let line = trf!("Сеансов: {}{}", "Sessions: {}{}", self.sessions, if held { " (wake lock held)" } else { "" });
            let line = JString::new(env, line)?;
            let package = context.get_package_name(env)?;
            let (icon, kind) = (JString::new(env, "ic_service_notification")?, JString::new(env, "drawable")?);
            let icon = context.get_resources(env)?.get_identifier(env, icon, kind, package)?;

            let builder = NotificationBuilder::new(env, context, channel)?;
            builder.set_content_title(env, env.as_cast::<JCharSequence>(&title)?)?;
            builder.set_content_text(env, env.as_cast::<JCharSequence>(&line)?)?;
            builder.set_small_icon(env, icon)?;
            builder.set_color(env, 0xFF7A_A7FF_u32 as i32)?;
            builder.set_ongoing(env, true)?;
            builder.set_show_when(env, false)?;
            builder.set_content_intent(env, window)?;
            let wake = if held {
                (ICON_LOCKED, "Release wake lock", WAKE_UNLOCK)
            } else {
                (ICON_LOCK, "Wake lock", WAKE_LOCK)
            };
            for (request, (icon, title, action)) in [(1, wake), (2, (ICON_DELETE, "Exit", STOP))] {
                let intent = own_intent(env, context, Some(action))?;
                let intent = PendingIntent::get_service(env, context, request, intent, flags)?;
                let icon = Icon::create_with_resource(env, context, icon)?;
                let title = JString::new(env, title)?;
                let action = ActionBuilder::new(env, icon, env.as_cast::<JCharSequence>(&title)?, intent)?.build(env)?;
                builder.add_action(env, action)?;
            }
            let notification = builder.build(env)?;
            if first {
                service.start_foreground(env, ID, notification)
            } else {
                manager.notify(env, ID, notification)
            }
        });
    }

    fn end(&mut self, env: &mut Env, service: &Service) -> Result<()> {
        self.wanted = false;
        self.hold(env, service);
        service.stop_foreground(env, REMOVE)
    }
}

/// Службу запустили или нажали кнопку уведомления. `true` — выбрано «Exit».
pub fn command(env: &mut Env, service: &JObject, intent: &JObject) -> Result<bool> {
    let action = if intent.is_null() {
        None
    } else {
        let action = env.as_cast::<Intent>(intent)?.get_action(env)?;
        text(env, action)?
    };
    let service = env.as_cast::<Service>(service)?;
    let mut state = lock(&STATE);
    state.service = Some(Arc::new(env.new_global_ref(&*service)?));
    match action.as_deref() {
        Some(WAKE_LOCK) => state.wanted = true,
        Some(WAKE_UNLOCK) => state.wanted = false,
        _ => {}
    }
    state.hold(env, &service);
    state.show(env, &service, true);
    if action.as_deref() != Some(STOP) {
        return Ok(false);
    }
    state.end(env, &service)?;
    service.stop_self(env)?;
    Ok(true)
}

pub fn gone(env: &mut Env, service: &JObject) -> Result<()> {
    let mut state = lock(&STATE);
    let Some(current) = state.service.clone() else { return Ok(()) };
    if env.is_same_object(&**current, service)? {
        state.end(env, &current)?;
        state.service = None;
    }
    Ok(())
}

/// Меняет число сеансов и блокировку сна. Возвращает, удерживается ли она.
fn change(f: impl FnOnce(&mut State)) -> bool {
    with_env("служба", |env| {
        let mut state = lock(&STATE);
        f(&mut state);
        if let Some(service) = state.service.clone() {
            state.hold(env, &service);
            state.show(env, &service, false);
        }
        Ok(state.wanted)
    })
    .unwrap_or(false)
}

pub fn update(sessions: usize, wake_lock: bool) {
    change(|state| (state.sessions, state.wanted) = (sessions, wake_lock));
}

pub fn toggle_wake_lock() -> bool {
    change(|state| state.wanted = !state.wanted)
}

pub fn stop() {
    with_env("остановка службы", |env| {
        let mut state = lock(&STATE);
        let Some(service) = state.service.clone() else { return Ok(()) };
        state.end(env, &service)?;
        service.stop_self(env)
    });
}
