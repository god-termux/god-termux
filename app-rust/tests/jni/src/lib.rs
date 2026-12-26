//! Настоящие `java.rs`, `editor.rs` и `keys.rs`, загруженные тестом в чистую виртуальную машину Android.
#![allow(dead_code)]
#[path = "../../../src/editor.rs"]
mod editor;
/// Язык телефона здесь не важен: тексты всегда русские.
#[macro_use]
mod i18n {
    pub fn tr(ru: &'static str, _: &'static str) -> &'static str {
        ru
    }
    macro_rules! trf {
        ($ru:literal, $en:literal $($args:tt)*) => { format!($ru $($args)*) };
    }
}
#[path = "../../../src/intake.rs"]
mod intake;
#[path = "../../../src/java.rs"]
mod java;
#[path = "../../../src/keys.rs"]
mod keys;
#[path = "../../../src/web.rs"]
mod web;

use jni::{
    errors::Result,
    objects::{JClass, JObject, JString},
    Env,
};
use std::sync::Mutex;

pub enum ImeEvent {
    Direct(String),
    Macro(i32, String),
    Draft(String, [usize; 2]),
    SendDraft(String),
}

/// Всё, что приложение получило от клавиатуры: по строке на событие.
static LOG: Mutex<String> = Mutex::new(String::new());

fn commit(event: ImeEvent) {
    note(match event {
        ImeEvent::Direct(text) => format!("direct {text:?}"),
        ImeEvent::Macro(token, text) => format!("macro{token} {text:?}"),
        ImeEvent::Draft(text, [start, end]) => format!("draft {text:?} {start} {end}"),
        ImeEvent::SendDraft(text) => format!("send {text:?}"),
    });
}

fn note(line: String) {
    let mut log = java::lock(&LOG);
    log.push_str(&line);
    log.push('\n');
}

/// Вместо окна приложения: то, о чём его просят, попадает в журнал.
mod jni_bridge {
    use super::{java::{Activity, Context}, note, Env, Result};

    pub const CLASS: &str = "dev.gpui.mobile.TerminalActivity";
    pub const RELOAD: i32 = 3;

    pub fn show_toast(_: &mut Env, _: &Context, text: &str, _: bool) -> Result<()> {
        Ok(note(format!("toast {text:?}")))
    }
    pub fn toast(text: &str) {
        note(format!("toast {text:?}"));
    }
    pub fn with_activity<R>(_: &str, _: impl FnOnce(&mut Env, &Activity) -> Result<R>) -> Option<R> {
        None
    }
    pub fn share(text: &str) {
        note(format!("share {text:?}"));
    }
    pub fn service_action(kind: i32) {
        note(format!("action {kind}"));
    }
    pub fn request_storage() {
        note("storage".into());
    }
}

/// Загружает адрес с байта `from` и пишет в журнал, что пришло.
fn fetch(url: &str, from: u64) {
    let (mut start, mut size, mut sum) = (None, 0u64, 0u64);
    let result = web::fetch(url, from, None, &mut |part| {
        match part {
            web::Part::From(at) => start = Some(at),
            web::Part::Bytes(bytes) => {
                size += bytes.len() as u64;
                sum = bytes.iter().fold(sum, |all, &b| all.wrapping_mul(31).wrapping_add(b as u64));
            }
        }
        // Приёмник отказался: так приложение останавливает слишком длинный ответ.
        if size > 1_000_000 { Err(std::io::ErrorKind::FileTooLarge.into()) } else { Ok(()) }
    });
    note(match result {
        Ok(()) => format!("from {start:?} size {size} sum {sum}"),
        Err(e) => format!("error {e}"),
    });
}

fn on_event(env: &mut Env, name: &str, this: &JObject, arg: &JObject, number: i32) -> Result<bool> {
    if name == "test task" {
        // Потоки приложения созданы не в Java: классы они находят иначе, чем главный.
        let thread = std::thread::spawn(|| java::on_main(|_| Ok(java::lock(&LOG).push_str("task\n"))));
        assert!(thread.join().is_ok());
        return Ok(true);
    }
    match name {
        "fetch" => {
            let url = env.as_cast::<JString>(arg)?.try_to_string(env)?;
            assert!(std::thread::spawn(move || fetch(&url, number as u64)).join().is_ok());
            Ok(true)
        }
        "share" => intake::share(env, this, arg, number != 0).map(|()| true),
        "receive" => intake::receive(env, this, arg).map(|()| true),
        _ => editor::event(env, None, name, this, arg, number),
    }
}

jni::bind_java_type! {
    Test => "dev.gpui.mobile.EditorTest",
    native_methods {
        static extern fn missing { sig = () -> JString, fn = missing },
        static extern fn events { sig = () -> JString, fn = events },
        static extern fn use_draft { sig = (editor: JObject, token: jint, multiline: jboolean), fn = use_draft },
        static extern fn select { sig = (start: jint, end: jint), fn = select },
        static extern fn menu { sig = (item: jint), fn = menu },
        static extern fn use_terminal { sig = (editor: JObject), fn = use_terminal },
    },
}

fn missing<'l>(env: &mut Env<'l>, _: JClass<'l>) -> Result<JString<'l>> {
    let lost = java::missing(env).join("\n");
    JString::new(env, lost)
}

fn events<'l>(env: &mut Env<'l>, _: JClass<'l>) -> Result<JString<'l>> {
    let log = std::mem::take(&mut *java::lock(&LOG));
    JString::new(env, log)
}

fn use_draft<'l>(env: &mut Env<'l>, _: JClass<'l>, view: JObject<'l>, token: i32, multiline: bool) -> Result<()> {
    editor::forget();
    let view = env.cast_local::<java::Editor>(view)?;
    editor::type_into(true, token);
    editor::adopt(env, &view, Some(multiline)).map(drop)
}

fn use_terminal<'l>(env: &mut Env<'l>, _: JClass<'l>, view: JObject<'l>) -> Result<()> {
    editor::forget();
    let view = env.cast_local::<java::Editor>(view)?;
    editor::adopt(env, &view, None).map(drop)
}

fn select<'l>(env: &mut Env<'l>, _: JClass<'l>, start: i32, end: i32) -> Result<()> {
    editor::select(env, start as usize, end as usize)
}

fn menu<'l>(env: &mut Env<'l>, _: JClass<'l>, item: i32) -> Result<()> {
    editor::menu(env, item)
}
