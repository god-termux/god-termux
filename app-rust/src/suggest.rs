//! Подсказки (история, команды, пакеты) и подсветка набираемой команды для Arch.
//! Bash остаётся на Readline: он только отмечает конец приглашения (OSC 133;B)
//! и запуск команды (OSC 133;C), всё остальное делается по экрану без процессов.
use crate::packages::{From, Names};
use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::time::SystemTime;

const HISTORY_BYTES: usize = 256 * 1024;

#[derive(Default)]
pub(crate) struct History(Vec<String>);

impl History {
    pub fn parse(bytes: &[u8]) -> Self {
        let tail = &bytes[bytes.len().saturating_sub(HISTORY_BYTES)..];
        let text = String::from_utf8_lossy(tail);
        // Управляющий символ в принятой подсказке Readline принял бы за клавишу.
        let usable = |l: &&str| !l.is_empty() && !l.starts_with('#') && !l.contains(|c: char| c.is_control());
        Self(text.lines().filter(usable).map(str::to_string).collect())
    }

    pub fn load() -> Self {
        let path = format!("{}/.bash_history", crate::paths::paths().home);
        fs::read(path).map(|b| Self::parse(&b)).unwrap_or_default()
    }

    /// Остаток самой свежей команды, начинающейся с набранного.
    pub fn suggest(&self, typed: &str) -> Option<&str> {
        if typed.trim().is_empty() {
            return None;
        }
        self.0.iter().rev().find_map(|l| l.strip_prefix(typed).filter(|rest| !rest.is_empty()))
    }

    /// Имена запущенных программ, свежие первыми.
    fn programs(&self) -> impl Iterator<Item = &str> {
        self.0.iter().rev().filter_map(|l| l.split(' ').find(|w| !w.is_empty()))
    }
}

/// Короче этого имя угадывать рано.
const MIN_PREFIX: usize = 2;

/// Имя, которое можно дописать в строку без кавычек.
pub(crate) fn plain(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"@._+-".contains(&b))
}

/// Самое короткое имя с таким началом: `zen` → `zenity`, а не `zenity-gtk3`.
/// Для целого имени подсказки нет. Список отсортирован.
pub(crate) fn shortest<'a>(names: &'a [String], typed: &str) -> Option<&'a str> {
    let first = names.partition_point(|n| n.as_str() < typed);
    let found = names[first..].iter().take_while(|n| n.starts_with(typed)).min_by_key(|n| n.len())?;
    (found.len() > typed.len()).then_some(found)
}

/// Откуда брать имена пакетов для этой команды.
fn packages(words: &[String]) -> Option<From> {
    let (program, args) = words.split_first()?;
    if !matches!(program.as_str(), "pacman" | "yay") {
        return None;
    }
    let short = |w: &&String| w.starts_with('-') && !w.starts_with("--");
    for word in args.iter().filter(short) {
        // У `-Qo` и `-Qp` аргумент — файл, а не пакет.
        match word.chars().find(char::is_ascii_uppercase) {
            Some('S') => return Some(From::Repos),
            Some('Q') if word.contains(['o', 'p']) => return None,
            Some('R' | 'Q' | 'D') => return Some(From::Installed),
            Some(_) => return None,
            None => {}
        }
    }
    for word in args {
        match word.as_str() {
            "--sync" => return Some(From::Repos),
            "--remove" | "--query" | "--database" => return Some(From::Installed),
            "--upgrade" | "--files" | "--deptest" => return None,
            _ => {}
        }
    }
    // `yay имя` ищет и ставит.
    (program == "yay").then_some(From::Repos)
}

/// Остаток строки: из истории, а если там нет — имя команды или пакета.
pub(crate) fn suggest(typed: &str, history: &History, commands: &Commands) -> Option<String> {
    suggest_with(typed, history, commands, crate::packages::names)
}

fn suggest_with(
    typed: &str,
    history: &History,
    commands: &Commands,
    names: impl Fn(From) -> Names,
) -> Option<String> {
    if let Some(rest) = history.suggest(typed) {
        return Some(rest.to_string());
    }
    let words = crate::highlight::unfinished(typed)?;
    let (word, before) = words.split_last()?;
    if word.len() < MIN_PREFIX || !plain(word) {
        return None;
    }
    let rest = |name: &str| name[word.len()..].to_string();
    if before.is_empty() {
        commands.complete(word, history).map(rest)
    } else {
        shortest(&names(packages(before)?), word).map(rest)
    }
}

/// Встроенные команды Bash. Ключевые слова знает сам разбор.
const BUILTINS: &str = ". : [ alias bg bind break builtin caller cd command compgen complete compopt continue declare \
    dirs disown echo enable eval exec exit export false fc fg getopts hash help history jobs kill let local logout \
    mapfile popd printf pushd pwd read readarray readonly return set shift shopt source suspend test times trap true \
    type typeset ulimit umask unalias unset wait";

/// Какие команды есть в оболочке. Псевдонимы, функции и PATH сообщает Bash
/// (OSC 7777;garch), каталоги перечитываются только после изменения.
#[derive(Default)]
pub(crate) struct Commands {
    named: HashSet<String>,
    dirs: Vec<(PathBuf, Option<SystemTime>, HashSet<String>)>,
}

impl Commands {
    pub fn set(&mut self, path: &str, names: &str) {
        let root = format!("{}/arch", crate::paths::paths().prefix());
        // Гость видит `/usr/bin`, а приложению нужен настоящий путь.
        let dirs = path.split(':').filter(|d| d.starts_with('/')).map(|dir| {
            PathBuf::from(if dir.starts_with("/data/") { dir.to_string() } else { format!("{root}{dir}") })
        });
        self.set_dirs(dirs.collect(), names);
    }

    fn set_dirs(&mut self, dirs: Vec<PathBuf>, names: &str) {
        self.named = names.split(' ').filter(|n| !n.is_empty()).map(str::to_string).collect();
        let mut old = std::mem::take(&mut self.dirs);
        self.dirs = dirs
            .into_iter()
            .map(|dir| match old.iter().position(|(d, ..)| *d == dir) {
                Some(i) => old.swap_remove(i),
                None => (dir, None, HashSet::new()),
            })
            .collect();
    }

    pub fn refresh(&mut self) {
        for (dir, seen, names) in &mut self.dirs {
            let changed = fs::metadata(&*dir).and_then(|m| m.modified()).ok();
            if changed == *seen {
                continue;
            }
            *seen = changed;
            *names = fs::read_dir(&*dir)
                .map(|list| list.flatten().filter_map(|e| e.file_name().into_string().ok()).collect())
                .unwrap_or_default();
        }
    }

    /// Пока Bash ничего не сообщил, любая команда считается известной.
    pub fn known(&self, name: &str) -> bool {
        self.dirs.iter().all(|(.., names)| names.is_empty())
            || self.named.contains(name)
            || self.dirs.iter().any(|(.., names)| names.contains(name))
            || BUILTINS.split(' ').any(|b| b == name)
    }

    /// Команда с таким началом: недавно запущенная, иначе самая короткая.
    /// Для целого имени подсказки нет.
    fn complete<'a>(&'a self, typed: &str, history: &'a History) -> Option<&'a str> {
        let all = || {
            let files = self.dirs.iter().flat_map(|(.., names)| names);
            files.chain(&self.named).map(String::as_str).chain(BUILTINS.split(' '))
        };
        let fits = |name: &&str| name.starts_with(typed) && plain(name);
        let best = all().filter(fits).min_by_key(|n| (n.len(), *n))?;
        if best.len() == typed.len() {
            return None;
        }
        let listed = |n: &&str| self.named.contains(*n) || self.dirs.iter().any(|(.., names)| names.contains(*n));
        history.programs().filter(fits).find(listed).or(Some(best))
    }
}

/// Место на экране, где кончается приглашение и начинается ввод.
pub(crate) struct Prompt {
    row: u16,
    col: u16,
    /// Текст строки до ввода: по нему приглашение находится после прокрутки.
    before: String,
    /// Предыдущие строки той же незаконченной команды.
    pub earlier: String,
}

impl Prompt {
    pub fn here(screen: &mut vt100::Screen, earlier: String) -> Self {
        let (row, col) = screen.cursor_position();
        let before = live(screen, |s| before(s, row, col));
        Self { row, col, before, earlier }
    }
}

/// `Screen::cell` учитывает прокрутку пользователя, а метки относятся к живому экрану.
fn live<T>(screen: &mut vt100::Screen, f: impl FnOnce(&vt100::Screen) -> T) -> T {
    let scrolled = screen.scrollback();
    screen.set_scrollback(0);
    let out = f(screen);
    screen.set_scrollback(scrolled);
    out
}

fn before(screen: &vt100::Screen, row: u16, col: u16) -> String {
    (0..col).filter_map(|c| screen.cell(row, c)).map(|c| if c.has_contents() { c.contents() } else { " " }).collect()
}

/// Продолжается ли строка экрана на следующей.
fn joined(screen: &vt100::Screen, row: u16) -> bool {
    let last = screen.size().1 - 1;
    screen.row_wrapped(row)
        || screen.cell(row, last).is_some_and(|c| c.has_contents() || c.is_wide_continuation())
        || wide_moved(screen, row)
}

/// Широкий символ не влез в последнюю колонку и ушёл на следующую строку.
fn wide_moved(screen: &vt100::Screen, row: u16) -> bool {
    let last = screen.size().1 - 1;
    screen.cell(row, last).is_some_and(|c| !c.has_contents() && !c.is_wide_continuation())
        && screen.cell(row, last - 1).is_some_and(|c| c.has_contents() || c.is_wide_continuation())
        && screen.cell(row + 1, 0).is_some_and(vt100::Cell::is_wide)
}

/// Команда, прочитанная с экрана.
pub(crate) struct Input {
    pub text: String,
    /// Клетка для каждого символа `text`.
    cells: Vec<(u16, u16)>,
    /// Курсор стоит в конце, подсказку можно показать.
    pub at_end: bool,
}

impl Input {
    /// Набираемая команда: вся, даже если курсор в середине или она перенесена.
    pub fn typing(screen: &vt100::Screen, prompt: &Prompt) -> Option<Self> {
        if screen.alternate_screen() || screen.hide_cursor() {
            return None;
        }
        let cursor = screen.cursor_position();
        Self::read(screen, prompt, cursor.0, Some(cursor))
    }

    fn read(screen: &vt100::Screen, prompt: &Prompt, end: u16, cursor: Option<(u16, u16)>) -> Option<Self> {
        let (rows, cols) = screen.size();
        let mut start = end;
        while start > prompt.row || before(screen, start, prompt.col) != prompt.before {
            if start == 0 || !joined(screen, start - 1) {
                return None;
            }
            start -= 1;
        }
        if cursor.is_some_and(|at| at < (start, prompt.col)) {
            return None;
        }
        let mut input = Self { text: String::new(), cells: Vec::new(), at_end: true };
        // Длина текста, которую нельзя обрезать как пустой хвост экрана.
        let mut keep = 0;
        let mut row = start;
        loop {
            let first = if row == start { prompt.col } else { 0 };
            let last = if row + 1 < rows && wide_moved(screen, row) { cols - 1 } else { cols };
            for col in first..last {
                let cell = screen.cell(row, col)?;
                if cell.is_wide_continuation() {
                    continue;
                }
                let text = if cell.has_contents() { cell.contents() } else { " " };
                input.text.push_str(text);
                input.cells.extend(text.chars().map(|_| (row, col)));
                if cursor.is_some_and(|at| (row, col) < at) {
                    keep = input.text.len();
                }
            }
            if row + 1 >= rows || (row >= end && !screen.row_wrapped(row)) {
                break;
            }
            row += 1;
        }
        let len = input.text.trim_end().len().max(keep);
        input.at_end = len == keep;
        input.text.truncate(len);
        input.cells.truncate(input.text.chars().count());
        Some(input)
    }

    /// Цвета клеток по возрастанию.
    pub fn colours(&self, earlier: &str, commands: &Commands) -> Vec<((u16, u16), u32)> {
        let known = |name: &str| commands.known(name);
        let colours = crate::highlight::highlight(&format!("{earlier}{}", self.text), &known);
        let skip = earlier.chars().count();
        self.cells.iter().zip(&colours[skip..]).filter_map(|(&cell, colour)| Some((cell, (*colour)?))).collect()
    }
}

/// Закрашивает запущенную команду прямо в буфере, чтобы цвета остались в прокрутке.
/// Возвращает её текст. Вызывается, когда Bash уже перевёл строку.
pub(crate) fn keep_colours<C: vt100::Callbacks>(
    parser: &mut vt100::Parser<C>,
    prompt: &Prompt,
    commands: &Commands,
) -> Option<String> {
    use std::fmt::Write as _;
    let end = parser.screen().cursor_position().0.checked_sub(1)?;
    let (text, paint) = live(parser.screen_mut(), |screen| {
        let input = Input::read(screen, prompt, end, None)?;
        let mut out = String::from("\x1b7");
        let mut colours = input.colours(&prompt.earlier, commands);
        colours.dedup_by_key(|(cell, _)| *cell);
        let mut next = None;
        for ((row, col), rgb) in colours {
            let cell = screen.cell(row, col)?;
            if next != Some((row, col, rgb)) {
                let (r, g, b) = (rgb >> 16, rgb >> 8 & 255, rgb & 255);
                let _ = write!(out, "\x1b[{};{}H\x1b[0;38;2;{r};{g};{b}m", row + 1, col + 1);
            }
            out.push_str(cell.contents());
            next = Some((row, col + if cell.is_wide() { 2 } else { 1 }, rgb));
        }
        out.push_str("\x1b8");
        Some((input.text, out))
    })?;
    parser.process(paint.as_bytes());
    Some(text)
}

/// Клавиши «вправо» и End принимают подсказку.
pub(crate) fn accepts(bytes: &[u8]) -> bool {
    matches!(bytes, b"\x1b[C" | b"\x1bOC" | b"\x1b[F" | b"\x1bOF")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newest_history_match_wins() {
        let h = History::parse("echo old\n#123\necho new\necho a\tb\nls\n".as_bytes());
        assert_eq!(h.suggest("ec"), Some("ho new"));
        assert_eq!(h.suggest("ls"), None);
        assert_eq!(h.suggest("  "), None);
    }

    fn typed(p: &mut vt100::Parser, prompt: &Prompt, bytes: &str) -> Option<(String, bool)> {
        p.process(bytes.as_bytes());
        Input::typing(p.screen(), prompt).map(|i| (i.text, i.at_end))
    }

    #[test]
    fn input_survives_editing_wrapping_and_scrolling() {
        let mut p = vt100::Parser::new(4, 10, 50);
        p.process("out\r\n~ › ".as_bytes());
        let prompt = Prompt::here(p.screen_mut(), String::new());
        let mut check = |bytes: &str, text: &str, end| {
            assert_eq!(typed(&mut p, &prompt, bytes), Some((text.to_string(), end)), "{bytes:?}");
        };
        check("", "", true);
        check("ls ", "ls ", true);
        check("-a", "ls -a", true);
        check("\x1b[2D", "ls -a", false);
        check("\x1b[2C bcdef", "ls -a bcdef", true);
        // Строка доросла до низа экрана, приглашение уехало вверх.
        check("0123456789012345", "ls -a bcdef0123456789012345", true);
        check("\x1b[A", "ls -a bcdef0123456789012345", false);
        // Чужой текст на месте приглашения.
        assert_eq!(typed(&mut p, &prompt, "\x1b[2J\x1b[2;1Hother text"), None);
    }

    #[test]
    fn wide_characters_keep_their_cells() {
        let mut p = vt100::Parser::new(4, 10, 0);
        p.process("~ › ".as_bytes());
        let prompt = Prompt::here(p.screen_mut(), String::new());
        p.process("ls a你好 -n".as_bytes());
        let input = Input::typing(p.screen(), &prompt).unwrap();
        assert_eq!(input.text, "ls a你好 -n");
        let colours = input.colours("", &Commands::default());
        assert_eq!(colours.last(), Some(&((1, 4), 0xfab387)));
    }

    #[test]
    fn commands_and_packages_are_suggested_in_their_places() {
        let set = |names: &str| names.split(' ').map(str::to_string).collect::<HashSet<_>>();
        let commands = Commands { named: set("ll pacman"), dirs: vec![(PathBuf::new(), None, set("paccache grep gresource pacman-key"))] };
        let history = History::parse(b"gresource list\npacman -Syu\n");
        let names = |from| {
            let list = if from == From::Installed { "foot gtk3 zlib" } else { "firefox firefox-i18n-uk gtk3 gtk4 zenity" };
            Names::new(list.split(' ').map(str::to_string).collect())
        };
        let check = |typed: &str, rest: Option<&str>| {
            assert_eq!(suggest_with(typed, &history, &commands, names).as_deref(), rest, "{typed:?}");
        };
        // История важнее всего.
        check("pac", Some("man -Syu"));
        check("ls | pac", Some("man"));
        check("ls | gr", Some("esource"));
        check("echo $(pacc", Some("ache"));
        check("echo \"$(pacc", Some("ache"));
        check("sudo pacman -S zen", Some("ity"));
        check("pacman -S foo zen", Some("ity"));
        check("pacman -S --needed fire", Some("fox"));
        check("yay zen", Some("ity"));
        check("pacman -Rns fo", Some("ot"));
        check("pacman --query zl", Some("ib"));
        // Целое имя, чужое место, кавычки, пробел в конце.
        for typed in [
            "ls | pacman", "ls | p", "pacman -S z", "pacman -S gtk3", "pacman -R zen", "pacman -Qo zl", "pacman -U zen",
            "pacman zen", "echo zen", "echo pac", "# pac", "x > pac", "'pac", "pacman -S 'zen", "pacman -S zen ", "echo $(ls) pac",
            "pacman -S $(ls) # zen",
        ] {
            check(typed, None);
        }
    }

    #[test]
    fn commands_follow_directory_changes() {
        let dir = std::env::temp_dir().join(format!("godtty-commands-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let mut c = Commands::default();
        assert!(c.known("anything"));
        fs::write(dir.join("one"), "").unwrap();
        c.set_dirs(vec![dir.clone()], "ll pacman");
        c.refresh();
        assert!(c.known("one") && c.known("ll") && c.known("cd") && !c.known("two"));
        fs::write(dir.join("two"), "").unwrap();
        c.dirs[0].1 = None;
        c.refresh();
        assert!(c.known("two"));
        fs::remove_dir_all(dir).unwrap();
    }
}
