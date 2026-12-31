//! Полоска целиком: `panel.html`, в который входят остальные файлы. Свой файл лежит
//! в папке видов, без него работает вшитый.
//!
//! `<include src="ИМЯ/chip.html"/>` вставляет значок виджета, `card.html` — карточку, `style.css` — стиль.
//! `*` вместо имени — все виджеты, которые не названы отдельно. Другой файл входит как есть.
use super::{check, escape, read_limited, Camera, CARD, CHIP, MAX_PAGE, PILL, STYLE};
use std::{collections::BTreeMap, fmt::Write, fs, io, path::Path};

const PAGE: &str = include_str!("panel.html");
/// Та же полоска, разделённая камерой посередине.
const SPLIT: &str = include_str!("camera.html");
const NESTED: usize = 8;
/// Вид виджета: значок и карточка.
pub type Looks = BTreeMap<String, [Option<String>; 2]>;

pub struct Panel {
    /// Своя разметка. Без неё работает вшитая.
    template: Option<String>,
    /// Почему свой файл не подошёл.
    error: Option<String>,
    pub height: f32,
}

/// Кусок разметки до вставки и путь вставки. Комментарии остаются как есть.
fn split(mut html: &str) -> Vec<(&str, Option<&str>)> {
    let mut out = vec![];
    let mut start = html;
    while let Some(at) = html.find('<') {
        let tail = &html[at..];
        if tail.starts_with("<!--") {
            html = tail.find("-->").map_or("", |end| &tail[end..]);
            continue;
        }
        let Some((tag, rest)) = tail.strip_prefix("<include").filter(|t| t.starts_with([' ', '\n', '\t'])).and_then(|t| t.split_once('>')) else {
            html = &tail[1..];
            continue;
        };
        let src = tag.split_once("src=").map_or("", |(_, v)| v.trim_end_matches('/').trim().trim_matches(['"', '\'']));
        out.push((&start[..start.len() - tail.len()], Some(src)));
        html = rest.trim_start().strip_prefix("</include>").unwrap_or(rest);
        start = html;
    }
    out.push((start, None));
    out
}

/// `mem/chip.html` — имя виджета и номер части.
fn widget(src: &str) -> Option<(&str, usize)> {
    let (name, file) = src.split_once('/')?;
    let part = ["chip.html", "card.html", "style.css"].iter().position(|f| *f == file)?;
    (name == "*" || super::valid(name)).then_some((name, part))
}

/// Вставляет обычные файлы. Они остаются в папке видов: `..` и полные пути не проходят.
fn expand(html: &str, dir: &Path, depth: usize) -> Result<String, String> {
    let mut out = String::new();
    for (text, src) in split(html) {
        out += text;
        let Some(src) = src else { break };
        if widget(src).is_some() {
            let _ = write!(out, "<include src=\"{src}\"/>");
            continue;
        }
        let inside = !src.is_empty() && Path::new(src).components().all(|c| matches!(c, std::path::Component::Normal(_)));
        let file = Some(src).filter(|_| inside && depth < NESTED).and_then(|s| read_limited(&dir.join(s), MAX_PAGE));
        out += &expand(&file.ok_or_else(|| format!("include src=\"{src}\""))?, dir, depth + 1)?;
        if out.len() as u64 > 4 * MAX_PAGE {
            return Err(format!("include src=\"{src}\""));
        }
    }
    Ok(out)
}

/// `--height: 32px` из стиля: столько места полоска занимает над терминалом.
fn height(css: &str) -> Option<f32> {
    let value = css.rsplit_once("--height:")?.1.split([';', '}']).next()?;
    value.trim().strip_suffix("px")?.trim().parse::<f32>().ok().filter(|h| h.is_finite()).map(|h| h.clamp(16.0, 200.0))
}

impl Panel {
    pub fn read(dir: &Path) -> Panel {
        let own = read_limited(&dir.join("panel.html"), MAX_PAGE).map(|html| {
            let html = expand(&html, dir, 0)?;
            let empty: String = split(&html).into_iter().map(|p| p.0).collect();
            let mut out = Vec::new();
            let read = rakit::html::parse(&empty, &mut rakit::diag::Log { file: "panel".into(), out: &mut out });
            let bad = out.into_iter().find(|d| d.severity == rakit::diag::Severity::Error);
            if read.is_some() && bad.is_none() { Ok(html) } else { Err(bad.map_or("HTML".into(), |d| d.message)) }
        });
        let (template, error) = match own {
            Some(Ok(html)) => (Some(html), None),
            Some(Err(e)) => (None, Some(e)),
            None => (None, None),
        };
        let css = read_limited(&dir.join("panel.css"), MAX_PAGE).unwrap_or_default();
        Panel { template, error, height: height(&css).or_else(|| height(STYLE)).unwrap_or(28.0) }
    }

    /// Своя полоска обходит камеру, только если в ней есть для этого место.
    pub fn avoids_camera(&self) -> bool {
        self.template.as_ref().is_none_or(|t| t.contains("class=\"camera\""))
    }

    /// Своя полоска без нашего стиля сама не отступит от краёв, тогда она уже экрана.
    pub fn avoids_sides(&self) -> bool {
        self.template.as_ref().is_none_or(|t| t.contains("class=\"bar\"") && t.contains("camera.css"))
    }

    /// Собирает документ. Чужой вид с ошибкой не должен ломать остальные, поэтому каждый проверяется отдельно.
    pub fn page(&self, names: &[&str], looks: &Looks, camera: Option<&Camera>) -> String {
        let plain = if camera.is_some_and(Camera::splits) { SPLIT } else { PAGE };
        let pieces = split(self.template.as_deref().unwrap_or(plain));
        let named: Vec<_> = pieces.iter().filter_map(|p| widget(p.1?)).collect();
        let mut out = String::new();
        for (text, src) in &pieces {
            out += text;
            let Some((name, part)) = src.and_then(widget) else { continue };
            if let (Some(e), 0) = (&self.error, part) {
                if name == "*" {
                    let _ = write!(out, "<p class=\"error\">panel.html: {}</p>", escape(e));
                }
            }
            for one in names.iter().filter(|n| if name == "*" { !named.contains(&(**n, part)) } else { **n == name }) {
                piece(&mut out, one, part, looks);
            }
        }
        out
    }
}

fn piece(out: &mut String, name: &str, part: usize, looks: &Looks) {
    if part == 2 {
        if looks.contains_key(name) {
            let _ = writeln!(out, "<link rel=\"stylesheet\" href=\"{name}/style.css\">");
        }
        return;
    }
    let plain = match (part, name) {
        (1, _) => CARD,
        (_, "mem" | "cpu" | "storage") => PILL,
        _ => CHIP,
    };
    let html = match looks.get(name).and_then(|p| p[part].as_deref()) {
        Some(text) => check(text).map_or_else(|| text.to_string(), |e| format!("<p class=\"error\">{}</p>", escape(&e))),
        None => plain.to_string(),
    };
    let _ = if part == 0 {
        writeln!(out, "<div class=\"chip w-{name}\" id=\"chip-{name}\" data-model=\"w-{name}\" data-class-on=\"open\" data-on-click=\"chip('{name}')\">{html}</div>")
    } else {
        writeln!(out, "<div data-model=\"w-{name}\"><div class=\"card w-{name}\" id=\"card-{name}\" data-if=\"open\">{html}</div></div>")
    };
}

/// Образцы, с которых `widget panel` начинает свою полоску.
pub fn samples(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    for (name, text) in [("panel.html", PAGE), ("camera.html", SPLIT), ("default.css", STYLE), ("chip.html", CHIP), ("pill.html", PILL), ("card.html", CARD)] {
        fs::write(dir.join(name), text)?;
    }
    Ok(())
}
