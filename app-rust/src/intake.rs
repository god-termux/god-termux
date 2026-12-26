//! То, что приходит снаружи: «Поделиться» из других приложений и команды своей оболочки
//! (termux-open, termux-setup-storage, termux-reload-settings).
use crate::i18n::tr;
use crate::{
    java::{attempt, on_main, text, with_env, Activity, ClipData, ContentResolver, Context, Intent, Uri, UriBuilder},
    jni_bridge::{self, RELOAD},
};
use jni::{
    errors::Result,
    objects::{JByteArray, JCharSequence, JObject, JObjectArray, JString},
    refs::Global,
    Env,
};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};

const SEND: &str = "android.intent.action.SEND";
const NEW_TASK: i32 = 1 << 28;
const GRANT_READ: i32 = 1;

// ---- «Поделиться»: файлы ложатся в ~/downloads, в строку ввода идут их пути или сам текст

/// Содержимое посылки задаёт чужое приложение, поэтому любая её часть может оказаться негодной.
fn received(env: &mut Env, intent: &Intent) -> (Vec<Global<Uri<'static>>>, Option<String>) {
    let files = attempt(env, "файлы посылки", |env| {
        let (action, key) = (intent.get_action(env)?, JString::new(env, "android.intent.extra.STREAM")?);
        let mut files = Vec::new();
        if text(env, action)?.as_deref() == Some("android.intent.action.SEND_MULTIPLE") {
            let all = intent.get_parcelable_array_list_extra(env, key)?;
            for i in 0..if all.is_null() { 0 } else { all.size(env)? } {
                let file = attempt(env, "файл посылки", |env| {
                    let item = all.get(env, i)?;
                    env.new_cast_global_ref::<Uri>(&item)
                });
                files.extend(file);
            }
        } else {
            let one = intent.get_parcelable_extra(env, key)?;
            files.push(env.new_cast_global_ref::<Uri>(&one)?);
        }
        files.retain(|file| !file.is_null());
        Ok(files)
    });
    let shared = attempt(env, "текст посылки", |env| {
        let key = JString::new(env, "android.intent.extra.TEXT")?;
        let value = intent.get_char_sequence_extra(env, key)?;
        text(env, value)
    });
    (files.unwrap_or_default(), shared.flatten())
}

pub fn share(env: &mut Env, window: &JObject, intent: &JObject, restored: bool) -> Result<()> {
    let window = env.as_cast::<Activity>(window)?;
    let (files, shared) = if restored { Default::default() } else { received(env, &*env.as_cast::<Intent>(intent)?) };
    if files.is_empty() {
        return finish(env, &window, shared);
    }
    jni_bridge::show_toast(env, &window.as_context(), tr("Сохраняю в ~/downloads…", "Saving to ~/downloads…"), false)?;
    let window = env.new_global_ref(&*window)?;
    std::thread::spawn(move || {
        let (mut paths, mut failure) = (String::new(), None);
        with_env("сохранение посылки", |env| {
            for uri in &files {
                match save(env, &window.as_context(), uri) {
                    Ok(name) => paths += &format!("~/downloads/{} ", quote(&name)),
                    Err(e) => failure = Some(e),
                }
            }
            Ok(())
        });
        on_main(move |env| {
            if let Some(e) = failure {
                jni_bridge::show_toast(env, &window.as_context(), &trf!("Не удалось сохранить: {e}", "Could not save: {e}"), true)?;
            }
            finish(env, &window, Some(paths).filter(|p| !p.is_empty()))
        });
    });
    Ok(())
}

/// Закрывает прозрачное окно посылки и, если есть что вставить, открывает терминал.
fn finish(env: &mut Env, window: &Activity, text: Option<String>) -> Result<()> {
    if let Some(text) = text {
        jni_bridge::share(&text);
        let (intent, class) = (Intent::new(env)?, JString::new(env, jni_bridge::CLASS)?);
        intent.set_class_name(env, window.as_context(), class)?;
        intent.add_flags(env, NEW_TASK)?;
        window.as_context().start_activity(env, intent)?;
    }
    window.finish(env)
}

fn save(env: &mut Env, context: &Context, uri: &Uri) -> io::Result<String> {
    let mut made = None;
    let mut reason = tr("файл недоступен", "the file is not available").to_string();
    let saved = attempt(env, "сохранение файла", |env| {
        let mut refuse = |why: &str| {
            reason = why.into();
            Ok(None)
        };
        let (scheme, authority) = (uri.get_scheme(env)?, uri.get_authority(env)?);
        let own = files_authority(env, context)?;
        // По file: чужое приложение заставило бы нас прочитать наши же закрытые файлы.
        if text(env, scheme)?.as_deref() != Some("content") {
            return refuse(tr("неизвестный источник", "unknown source"));
        }
        if text(env, authority)? == Some(own) {
            return refuse(tr("файл уже в терминале", "the file is already in the terminal"));
        }
        let resolver = context.get_content_resolver(env)?;
        let name = attempt(env, "имя файла", |env| display_name(env, &resolver, uri)).flatten();
        let home = context.get_files_dir(env)?.get_absolute_path(env)?.try_to_string(env)?;
        let (path, mut file) = match create(&Path::new(&home).join("home/downloads"), &clean(name.as_deref())) {
            Ok(created) => created,
            Err(e) => return refuse(&e.to_string()),
        };
        made = Some(path.clone());
        let input = resolver.open_input_stream(env, uri)?;
        if input.is_null() {
            return refuse(tr("файл недоступен", "the file is not available"));
        }
        let buffer = JByteArray::new(env, 1 << 16)?;
        let mut bytes = vec![0i8; 1 << 16];
        let copied = loop {
            match input.read(env, &buffer) {
                Ok(n) if n <= 0 => break Ok(Ok(())),
                Ok(n) => {
                    let part = &mut bytes[..n as usize];
                    buffer.get_region(env, 0, part)?;
                    let part: Vec<u8> = part.iter().map(|&b| b as u8).collect();
                    if let Err(e) = file.write_all(&part) {
                        break Ok(Err(e));
                    }
                }
                Err(e) => break Err(e),
            }
        };
        if copied.is_ok() {
            input.close(env)?;
        }
        if let Err(e) = copied? {
            return refuse(&e.to_string());
        }
        Ok(path.file_name().map(|name| name.to_string_lossy().into_owned()))
    });
    saved.flatten().ok_or_else(|| {
        // Половина файла хуже, чем ничего.
        if let Some(path) = made {
            let _ = fs::remove_file(path);
        }
        io::Error::other(reason)
    })
}

fn display_name(env: &mut Env, resolver: &ContentResolver, uri: &Uri) -> Result<Option<String>> {
    let column = JString::new(env, "_display_name")?;
    let columns = JObjectArray::<JString>::new(env, 1, &column)?;
    let cursor = resolver.query(env, uri, &columns, JString::null(), JObjectArray::<JString>::null(), JString::null())?;
    if cursor.is_null() {
        return Ok(None);
    }
    let name = attempt(env, "имя файла", |env| {
        if !cursor.move_to_first(env)? {
            return Ok(None);
        }
        let name = cursor.get_string(env, 0)?;
        text(env, name)
    });
    cursor.close(env)?;
    Ok(name.flatten())
}

/// Ничего не затирает: рядом с `a.txt` появится `a (1).txt`.
fn create(dir: &Path, name: &str) -> io::Result<(PathBuf, File)> {
    fs::create_dir_all(dir)?;
    let (stem, ext) = match name.rfind('.') {
        Some(dot) if dot > 0 => name.split_at(dot),
        _ => (name, ""),
    };
    let mut path = dir.join(name);
    for i in 1.. {
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => path = dir.join(format!("{stem} ({i}){ext}")),
            file => return Ok((path, file?)),
        }
    }
    unreachable!()
}

/// Имя файла из чужого приложения: без папок, управляющих символов и точки в начале.
fn clean(name: Option<&str>) -> String {
    let name: String =
        name.unwrap_or_default().chars().map(|c| if c == '/' || c.is_ascii_control() { '_' } else { c }).collect();
    // Android не принимает имена длиннее 255 байт, а расширение в конце важнее начала.
    let mut rest = name.as_str();
    while rest.encode_utf16().count() > 80 {
        rest = &rest[rest.chars().next().map_or(0, char::len_utf8)..];
    }
    let rest = rest.trim_start_matches('.');
    if rest.trim().is_empty() { "shared".into() } else { rest.into() }
}

fn quote(name: &str) -> String {
    if name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b)) {
        name.into()
    } else {
        format!("'{}'", name.replace('\'', r"'\''"))
    }
}

// ---- Команды оболочки

fn files_authority(env: &mut Env, context: &Context) -> Result<String> {
    Ok(context.get_package_name(env)?.try_to_string(env)? + ".files")
}

fn extra(env: &mut Env, intent: &Intent, name: &str) -> Result<Option<String>> {
    let name = JString::new(env, name)?;
    let value = intent.get_string_extra(env, name)?;
    text(env, value)
}

pub fn receive(env: &mut Env, context: &JObject, intent: &JObject) -> Result<()> {
    let (context, intent) = (env.as_cast::<Context>(context)?, env.as_cast::<Intent>(intent)?);
    let action = intent.get_action(env)?;
    let action = text(env, action)?.unwrap_or_default();
    if action.ends_with(".app.reload_style") {
        if extra(env, &intent, &action)?.as_deref() == Some("storage") {
            jni_bridge::request_storage();
        } else {
            jni_bridge::service_action(RELOAD);
        }
        return Ok(());
    }
    let uri = intent.get_data(env)?;
    let Some(data) = text(env, &uri)? else { return Ok(()) };
    let kind = extra(env, &intent, "content-type")?;
    let chooser = JString::new(env, "chooser")?;
    let chooser = intent.get_boolean_extra(env, chooser, false)?;
    if let Err(message) = open(env, &context, &uri, &data, kind, action == SEND, chooser) {
        jni_bridge::show_toast(env, &context, &message, true)?;
    }
    Ok(())
}

/// Файл, который назвал termux-open. Без схемы это путь как есть: `#`, `?` и `%` в нём обычные символы.
fn local_file(data: &str) -> Option<PathBuf> {
    if let Some(path) = data.strip_prefix("file://") {
        return Some(PathBuf::from(decode(path)));
    }
    let (scheme, _) = data.split_once(':').unwrap_or_default();
    let is_scheme = scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme.bytes().all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b));
    (!is_scheme).then(|| PathBuf::from(data))
}

fn decode(text: &str) -> String {
    let (bytes, mut out, mut i) = (text.as_bytes(), Vec::new(), 0);
    while i < bytes.len() {
        let code = bytes.get(i + 1..i + 3).filter(|_| bytes[i] == b'%');
        let code = code.and_then(|hex| std::str::from_utf8(hex).ok()).and_then(|hex| u8::from_str_radix(hex, 16).ok());
        out.push(code.unwrap_or(bytes[i]));
        i += if code.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Открывает установщик Android для скачанного APK.
pub fn install(apk: &Path) {
    let data = apk.to_string_lossy().into_owned();
    let result = jni_bridge::with_activity("установка", |env, act| {
        let address = JString::new(env, &data)?;
        let link = Uri::parse(env, address)?;
        Ok(open(env, &act.as_context(), &link, &data, Some("application/vnd.android.package-archive".into()), false, false))
    });
    if let Some(Err(e)) = result {
        jni_bridge::toast(&e);
    }
}

fn open(
    env: &mut Env,
    context: &Context,
    link: &Uri,
    data: &str,
    kind: Option<String>,
    send: bool,
    chooser: bool,
) -> std::result::Result<(), String> {
    let file = local_file(data);
    if let Some(path) = file.as_deref().filter(|p| !p.is_file() || File::open(p).is_err()) {
        return Err(trf!("Не могу прочитать {}", "Cannot read {}", path.display()));
    }
    let opened = attempt(env, "termux-open", |env| {
        let action = JString::new(env, if send { SEND } else { "android.intent.action.VIEW" })?;
        let out = Intent::with_action(env, action)?;
        let kind = kind.map(|kind| JString::new(env, kind)).transpose()?;
        if let Some(path) = file {
            let (scheme, authority) = (JString::new(env, "content")?, files_authority(env, context)?);
            let (authority, path_text) = (JString::new(env, authority)?, JString::new(env, path.to_string_lossy())?);
            let builder = UriBuilder::new(env)?;
            builder.scheme(env, scheme)?;
            builder.authority(env, authority)?;
            builder.path(env, path_text)?;
            let uri = builder.build(env)?;
            // Тип по расширению знает наш же поставщик файлов.
            let kind = match kind {
                Some(kind) => kind,
                None => context.get_content_resolver(env)?.get_type(env, &uri)?,
            };
            if send {
                let key = JString::new(env, "android.intent.extra.STREAM")?;
                let label = JString::new(env, path.file_name().unwrap_or_default().to_string_lossy())?;
                let clip = ClipData::new_raw_uri(env, env.as_cast::<JCharSequence>(&label)?, &uri)?;
                out.set_type(env, kind)?;
                out.put_parcelable(env, key, uri.as_parcelable())?;
                out.set_clip_data(env, clip)?;
            } else {
                out.set_data_and_type(env, &uri, kind)?;
            }
            out.add_flags(env, GRANT_READ)?;
        } else if send {
            let (key, value) = (JString::new(env, "android.intent.extra.TEXT")?, JString::new(env, data)?);
            let kind = kind.map_or_else(|| JString::new(env, "text/plain"), Ok)?;
            out.put_string(env, key, value)?;
            out.set_type(env, kind)?;
        } else if let Some(kind) = kind {
            out.set_data_and_type(env, link, kind)?;
        } else {
            out.set_data(env, link)?;
        }
        let out = if send || chooser { Intent::create_chooser(env, out, JCharSequence::null())? } else { out };
        out.add_flags(env, NEW_TASK)?;
        context.start_activity(env, out)
    });
    opened.ok_or_else(|| tr("Нет приложения, чтобы открыть это", "No app can open this").into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_from_other_apps_are_safe() {
        assert_eq!(clean(None), "shared");
        assert_eq!(clean(Some("..")), "shared");
        assert_eq!(clean(Some(" ")), "shared");
        assert_eq!(clean(Some("../../a\n.txt")), "_.._a_.txt");
        assert_eq!(clean(Some(".bashrc")), "bashrc");
        assert_eq!(clean(Some("отчёт №1.pdf")), "отчёт №1.pdf");
        let long = clean(Some(&("🙂".repeat(100) + ".txt")));
        assert!(long.ends_with("🙂.txt") && long.encode_utf16().count() <= 80);
    }

    #[test]
    fn shell_sees_one_word() {
        assert_eq!(quote("a-1.txt"), "a-1.txt");
        assert_eq!(quote("a b.txt"), "'a b.txt'");
        assert_eq!(quote("a'$(x).txt"), r"'a'\''$(x).txt'");
        assert_eq!(quote("отчёт"), "'отчёт'");
    }

    #[test]
    fn saved_files_do_not_replace_each_other() {
        let dir = std::env::temp_dir().join(format!("godtty-intake-{}", std::process::id()));
        let name = |name: &str| create(&dir, name).unwrap().0.file_name().unwrap().to_str().unwrap().to_string();
        assert_eq!([name("a.txt"), name("a.txt"), name("a.txt")], ["a.txt", "a (1).txt", "a (2).txt"]);
        assert_eq!([name("b"), name("b")], ["b", "b (1)"]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn termux_open_tells_files_from_links() {
        let file = |data: &str| local_file(data).map(|p| p.to_str().unwrap().to_string());
        assert_eq!(file("/sdcard/a#1?%20.txt").as_deref(), Some("/sdcard/a#1?%20.txt"));
        assert_eq!(file("a.txt").as_deref(), Some("a.txt"));
        assert_eq!(file("/tmp/12:30.log").as_deref(), Some("/tmp/12:30.log"));
        assert_eq!(file("file:///tmp/%D0%B0%201%.txt").as_deref(), Some("/tmp/а 1%.txt"));
        for link in ["https://a.b/c", "mailto:a@b.c", "tel:112", "content://x/1"] {
            assert_eq!(file(link), None, "{link}");
        }
    }
}
