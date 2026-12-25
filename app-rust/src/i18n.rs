//! Язык интерфейса. Оба текста стоят рядом прямо в коде, поэтому непереведённых строк не бывает.
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU8, Ordering::Relaxed};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lang {
    Ru,
    En,
    /// Как в телефоне.
    #[default]
    #[serde(other)]
    Auto,
}

/// 0 — русский, 1 — английский, 2 — ещё не решено. «Поделиться» работает и без окна приложения.
#[cfg(not(test))]
static ENGLISH: AtomicU8 = AtomicU8::new(2);

// Проверки идут одновременно, у каждой свой язык.
#[cfg(test)]
thread_local!(static LOCAL: AtomicU8 = const { AtomicU8::new(0) });
#[cfg(test)]
struct Local;
#[cfg(test)]
impl Local {
    fn load(&self, order: std::sync::atomic::Ordering) -> u8 {
        LOCAL.with(|v| v.load(order))
    }
    fn store(&self, value: u8, order: std::sync::atomic::Ordering) {
        LOCAL.with(|v| v.store(value, order));
    }
}
#[cfg(test)]
static ENGLISH: Local = Local;

pub fn english() -> bool {
    if ENGLISH.load(Relaxed) == 2 {
        set(Lang::Auto);
    }
    ENGLISH.load(Relaxed) == 1
}

/// Русский или английский текст, смотря какой язык выбран.
pub fn tr(ru: &'static str, en: &'static str) -> &'static str {
    if english() { en } else { ru }
}

/// То же для `format!`: `trf!("Окон: {n}", "Windows: {n}")`.
macro_rules! trf {
    ($ru:literal, $en:literal $($args:tt)*) => {
        if $crate::i18n::english() { format!($en $($args)*) } else { format!($ru $($args)*) }
    };
}

/// Язык телефона, например `ru-RU`.
fn system() -> String {
    let mut value = [0u8; libc::PROP_VALUE_MAX as usize];
    let len = ["persist.sys.locale", "ro.product.locale"].iter().find_map(|name| {
        let name = std::ffi::CString::new(*name).ok()?;
        // SAFETY: буфер размером PROP_VALUE_MAX, как требует bionic.
        let len = unsafe { libc::__system_property_get(name.as_ptr(), value.as_mut_ptr().cast()) };
        (len > 0).then_some(len as usize)
    });
    String::from_utf8_lossy(&value[..len.unwrap_or(0)]).into_owned()
}

pub fn set(lang: Lang) {
    let english = match lang {
        Lang::Auto => !system().starts_with("ru"),
        Lang::Ru => false,
        Lang::En => true,
    };
    ENGLISH.store(english.into(), Relaxed);
}

#[cfg(test)]
#[test]
fn an_unknown_language_in_the_file_is_not_an_error() {
    let read = |s: &str| serde_json::from_str::<Lang>(s).unwrap();
    assert_eq!([read("\"ru\""), read("\"en\""), read("\"auto\""), read("\"de\"")], [Lang::Ru, Lang::En, Lang::Auto, Lang::Auto]);
    assert_eq!(serde_json::to_string(&Lang::En).unwrap(), "\"en\"");
}
