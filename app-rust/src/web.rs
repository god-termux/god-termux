//! Загрузка по HTTP средствами Android.
use crate::{
    i18n::tr,
    java::{self, HttpConnection, Url},
};
use jni::objects::{JByteArray, JString};
use std::{
    io,
    sync::atomic::{AtomicBool, Ordering},
};

pub enum Part<'a> {
    /// С какого байта сервер отдаёт файл.
    From(u64),
    Bytes(&'a [u8]),
}

pub type Sink<'a> = &'a mut dyn FnMut(Part) -> io::Result<()>;

/// Читает адрес средствами Android: сертификаты и прокси берутся из системы. Прервать можно через `stop`.
pub fn fetch(url: &str, from: u64, stop: Option<&AtomicBool>, sink: Sink) -> Result<(), String> {
    let mut failed = None;
    let done = java::with_env("загрузка", |env| {
        let address = JString::new(env, url)?;
        let connection = Url::new(env, address)?.open_connection(env)?;
        let http = env.as_cast::<HttpConnection>(&connection)?;
        http.set_connect_timeout(env, 15_000)?;
        http.set_read_timeout(env, 30_000)?;
        let mut header = |name: &str, value: &str| {
            let (name, value) = (JString::new(env, name)?, JString::new(env, value)?);
            http.set_request_property(env, name, value)
        };
        header("User-Agent", "God-Terminal")?;
        // Иначе Android просит сжатый ответ и не знает его длины.
        header("Accept-Encoding", "identity")?;
        if from > 0 {
            header("Range", &format!("bytes={from}-"))?;
        }
        let code = http.get_response_code(env)?;
        let start = match code {
            200 => 0,
            206 => from,
            _ => {
                failed = Some(trf!("Сервер ответил кодом {code}", "The server replied with code {code}"));
                http.disconnect(env)?;
                return Ok(());
            }
        };
        let input = http.get_input_stream(env)?;
        let buffer = JByteArray::new(env, 1 << 16)?;
        let mut bytes = vec![0i8; 1 << 16];
        let mut result = sink(Part::From(start));
        while result.is_ok() {
            let n = input.read(env, &buffer)?;
            if n <= 0 {
                break;
            }
            let part = &mut bytes[..n as usize];
            buffer.get_region(env, 0, part)?;
            // SAFETY: i8 и u8 одного размера, срез живёт до конца вызова.
            let part = unsafe { std::slice::from_raw_parts(part.as_ptr().cast::<u8>(), part.len()) };
            result = if stop.is_some_and(|s| s.load(Ordering::Relaxed)) { Err(io::ErrorKind::Interrupted.into()) } else { sink(Part::Bytes(part)) };
        }
        if let Err(e) = result {
            failed = Some(trf!("Загрузка остановлена: {e}", "Download stopped: {e}"));
        }
        http.disconnect(env)
    });
    match (failed, done) {
        (Some(e), _) => Err(e),
        (None, Some(())) => Ok(()),
        (None, None) => Err(tr("Нет связи с сервером. Проверьте интернет", "No connection to the server. Check the internet").into()),
    }
}
