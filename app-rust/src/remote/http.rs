//! Ровно столько HTTP/1.1, сколько нужно своей странице: строка запроса, заголовки, тело, ответ.
use std::io::{self, BufRead, Read, Write};

/// Строка запроса со всеми заголовками.
const HEAD: u64 = 16 << 10;
/// Самое большое тело — вставленный текст.
const BODY: usize = 4 << 20;

#[derive(Debug, Default, PartialEq)]
pub struct Request {
    pub get: bool,
    pub path: String,
    pub host: String,
    pub origin: Option<String>,
    /// То, что после `Authorization: Bearer`.
    pub key: String,
    pub length: usize,
}

fn bad(text: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, text)
}

/// Читает запрос без тела. `None` — собеседник закончил разговор.
pub fn read(from: &mut impl BufRead) -> io::Result<Option<Request>> {
    let mut from = from.take(HEAD);
    let mut line = |first: bool| -> io::Result<Option<String>> {
        let mut raw = Vec::new();
        if from.read_until(b'\n', &mut raw)? == 0 && first {
            return Ok(None);
        }
        let line = raw.strip_suffix(b"\n").ok_or_else(|| bad("line"))?;
        String::from_utf8(line.strip_suffix(b"\r").unwrap_or(line).to_vec()).map(Some).map_err(|_| bad("utf8"))
    };
    let Some(start) = line(true)? else { return Ok(None) };
    let mut words = start.split(' ');
    let (Some(method), Some(path), Some("HTTP/1.1"), None) = (words.next(), words.next(), words.next(), words.next()) else {
        return Err(bad("start"));
    };
    let mut request = Request { path: path.into(), ..Default::default() };
    request.get = match method {
        "GET" => true,
        "POST" => false,
        _ => return Err(bad("method")),
    };
    let mut length = None;
    while let Some(line) = line(false)?.filter(|l| !l.is_empty()) {
        let (name, value) = line.split_once(':').ok_or_else(|| bad("header"))?;
        let value = value.trim();
        match name.to_ascii_lowercase().as_str() {
            "host" => request.host = value.into(),
            "origin" => request.origin = Some(value.into()),
            "authorization" => request.key = value.strip_prefix("Bearer ").unwrap_or_default().trim().into(),
            // Второе число или тело кусками сдвинули бы начало следующего запроса.
            "content-length" if length.is_some() => return Err(bad("length")),
            "content-length" => length = Some(value.parse().ok().filter(|n| *n <= BODY).ok_or_else(|| bad("length"))?),
            "transfer-encoding" => return Err(bad("encoding")),
            _ => {}
        }
    }
    request.length = length.unwrap_or(0);
    Ok(Some(request))
}

impl Request {
    pub fn body(&self, from: &mut impl Read) -> io::Result<Vec<u8>> {
        let mut body = vec![0; self.length];
        from.read_exact(&mut body)?;
        Ok(body)
    }

    /// Открыта ли страница по адресу телефона. Чужой сайт может навести своё имя на 127.0.0.1,
    /// но имя останется в `Host`, поэтому подходят только числа и `localhost`.
    pub fn is_ours(&self) -> bool {
        let name = self.host.rsplit_once(':').map_or(self.host.as_str(), |(name, _)| name);
        let known = name == "localhost" || name.parse::<std::net::Ipv4Addr>().is_ok();
        known && self.origin.as_ref().is_none_or(|o| o.strip_prefix("http://") == Some(&self.host))
    }
}

/// Страница берёт всё только у себя, не открывается внутри чужих и не оставляет следов в кеше.
const COMMON: &str = "Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\n\
    Referrer-Policy: no-referrer\r\nCross-Origin-Resource-Policy: same-origin\r\n\
    Content-Security-Policy: default-src 'none'; script-src 'self'; style-src 'self'; font-src 'self'; \
    connect-src 'self'; img-src data:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'\r\n";

pub fn reply(to: &mut impl Write, status: &str, kind: &str, body: &[u8]) -> io::Result<()> {
    let mut out = format!("HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n{COMMON}\r\n", body.len()).into_bytes();
    out.extend_from_slice(body);
    to.write_all(&out)
}

/// Начало ответа без конца: дальше идут куски от [`chunk`].
pub fn open(to: &mut impl Write) -> io::Result<()> {
    write!(to, "HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\nTransfer-Encoding: chunked\r\n{COMMON}\r\n")
}

pub fn chunk(to: &mut impl Write, text: &str) -> io::Result<()> {
    to.write_all(format!("{:x}\r\n{text}\r\n", text.len()).as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> io::Result<Option<Request>> {
        read(&mut text.as_bytes())
    }

    #[test]
    fn a_request_is_read_up_to_its_body() {
        let text = "POST /api/do HTTP/1.1\r\nHost: 127.0.0.1:5\r\nauthorization: Bearer ab-cd\r\nContent-Length: 2\r\n\r\nhiGET / HTTP/1.1\r\n\r\n";
        let mut from = text.as_bytes();
        let first = read(&mut from).unwrap().unwrap();
        assert_eq!((first.get, first.path.as_str(), first.key.as_str()), (false, "/api/do", "ab-cd"));
        assert_eq!(first.body(&mut from).unwrap(), b"hi");
        assert!(read(&mut from).unwrap().unwrap().get);
        assert_eq!(read(&mut from).unwrap(), None);
    }

    #[test]
    fn broken_requests_are_refused() {
        let long = format!("GET / HTTP/1.1\r\nA: {}\r\n\r\n", "a".repeat(HEAD as usize));
        for text in [
            "GET /",
            "GET / HTTP/1.0\r\n\r\n",
            "PUT / HTTP/1.1\r\n\r\n",
            "GET / HTTP/1.1\r\nno colon\r\n\r\n",
            "GET / HTTP/1.1\r\nHost: a",
            "POST / HTTP/1.1\r\nContent-Length: 99999999999\r\n\r\n",
            "POST / HTTP/1.1\r\nContent-Length: -1\r\n\r\n",
            "POST / HTTP/1.1\r\nContent-Length: 1\r\nContent-Length: 2\r\n\r\n",
            "POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n",
            &long,
        ] {
            assert!(parse(text).is_err(), "{}", &text[..text.len().min(60)]);
        }
    }

    #[test]
    fn only_our_own_address_opens_the_page() {
        let ours = |host: &str, origin: Option<&str>| Request { host: host.into(), origin: origin.map(Into::into), ..Default::default() }.is_ours();
        for host in ["127.0.0.1:7", "localhost:7", "192.168.1.5:7"] {
            assert!(ours(host, None));
            assert!(ours(host, Some(&format!("http://{host}"))));
        }
        for host in ["", "evil.example", "evil.example:7", "127.0.0.1.evil.example:7", "localhost.evil:7"] {
            assert!(!ours(host, None), "{host}");
        }
        for origin in ["null", "http://127.0.0.1:8", "https://evil.example"] {
            assert!(!ours("127.0.0.1:7", Some(origin)), "{origin}");
        }
    }
}
