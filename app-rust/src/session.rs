//! Управление сеансами терминала (`Session`, `SessionManager`), обработка OSC/BEL, выделения, URL и мыши.

use crate::i18n::tr;
use std::{os::unix::fs::MetadataExt, sync::mpsc::Sender};

use vt100::{Callbacks, MouseProtocolEncoding, MouseProtocolMode};

use crate::wayland;
use crate::suggest::{self, Commands, History, Input, Prompt};
use crate::{config::CursorStyle, pty, ui_chrome::SessionEntryView};

/// Максимальное число одновременных сеансов (`PLAN.md`, шаг 1).
pub const MAX_SESSIONS: usize = 8;

/// Максимальный объём сырого лога вывода на сеанс для reflow при смене колонок (`1 МиБ`).
const MAX_RAW_LOG_BYTES: usize = 1 << 20;

/// Событие мыши для программы в терминале. Кнопки: 0 левая, 1 средняя, 2 правая.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseReportKind {
    Down(u8),
    Drag(u8),
    Up(u8),
    /// Движение без нажатых кнопок.
    Hover,
    WheelUp,
    WheelDown,
}

/// Перехватчик управляющих последовательностей `vt100` (OSC `0`/`2`, OSC `52`, `BEL`, `DECSCUSR`).
#[derive(Default)]
pub struct VtCallbacks {
    pub osc_title: String,
    pub cursor_style_override: Option<CursorStyle>,
    pub bell_pending: bool,
    pub clipboard_pending: Option<String>,
    pub replaying: bool,
    /// Конец приглашения (OSC 133;B), пока команда не запущена.
    prompt: Option<Prompt>,
    prompt_fresh: bool,
    /// Ввод строки закончен (OSC 133;C); `true`, если команда продолжится на следующей.
    entered: Option<bool>,
    /// Начало незаконченной многострочной команды.
    earlier: String,
    /// PATH и имена псевдонимов и функций от Bash.
    shell: Option<(String, String)>,
    links: Links,
}

/// Ссылки за словами (OSC 8). Ячейки `vt100` их не хранят, поэтому помним текст ссылки
/// и ищем его в строке под пальцем: так она находится и после прокрутки.
#[derive(Default)]
struct Links {
    /// Адрес и место начала ссылки, которая сейчас выводится.
    open: Option<(String, u16, u16)>,
    /// Строка, начало и конец последней записи: программы рвут ссылку на куски при смене стиля.
    last: Option<(u16, u16, u16)>,
    /// Текст и адрес, новые в конце.
    seen: std::collections::VecDeque<(String, String)>,
}

impl Links {
    fn mark(&mut self, screen: &vt100::Screen, uri: String) {
        let (row, col) = screen.cursor_position();
        if let Some((uri, from, start)) = self.open.take() {
            let (rows, cols) = screen.size();
            if from == row && start < col {
                self.add(screen, uri, row, start, col);
            } else if from < row && row + 1 < rows {
                // На последней строке экран мог сдвинуться, тогда начало уже не там.
                for r in from..=row {
                    let (a, b) = (if r == from { start } else { 0 }, if r == row { col } else { cols });
                    self.add(screen, uri.clone(), r, a, b);
                }
            }
        }
        if uri.starts_with("https://") || uri.starts_with("http://") {
            self.open = Some((uri, row, col));
        }
    }

    fn add(&mut self, screen: &vt100::Screen, uri: String, row: u16, mut start: u16, end: u16) {
        if let (Some((r, a, b)), Some((_, known))) = (self.last, self.seen.back()) {
            if r == row && b == start && *known == uri {
                start = a;
                self.seen.pop_back();
            }
        }
        self.last = Some((row, start, end));
        let text = screen.contents_between(row, start, row, end);
        self.seen.push_back((text.trim().to_string(), uri));
        if self.seen.len() > 200 {
            self.seen.pop_front();
        }
    }

    fn at(&self, screen: &vt100::Screen, row: u16, col: u16) -> Option<&str> {
        let (mut line, mut starts) = (String::new(), Vec::new());
        for c in 0..screen.size().1 {
            let Some(cell) = screen.cell(row, c).filter(|cell| !cell.is_wide_continuation()) else { continue };
            starts.push((line.len(), c));
            line.push_str(if cell.has_contents() { cell.contents() } else { " " });
        }
        let byte = starts.iter().rev().find(|(_, c)| *c <= col)?.0;
        self.seen.iter().rev().filter(|(text, _)| !text.is_empty()).find_map(|(text, uri)| {
            line.match_indices(text.as_str()).any(|(at, _)| (at..at + text.len()).contains(&byte)).then_some(uri.as_str())
        })
    }
}

impl Callbacks for VtCallbacks {
    fn unhandled_osc(&mut self, screen: &mut vt100::Screen, params: &[&[u8]]) {
        match params {
            [b"133", b"B", more @ ..] => {
                let earlier = std::mem::take(&mut self.earlier);
                self.prompt = Some(Prompt::here(screen, if more.is_empty() { String::new() } else { earlier }));
                self.prompt_fresh = !self.replaying;
            }
            [b"133", b"C", more @ ..] => self.entered = Some(!more.is_empty()),
            [b"8", _, uri @ ..] => self.links.mark(screen, String::from_utf8_lossy(&uri.join(&b';')).into_owned()),
            [b"7777", b"garch", path, names] if !self.replaying => {
                let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
                self.shell = Some((text(path), text(names)));
            }
            _ => {}
        }
    }

    fn audible_bell(&mut self, _: &mut vt100::Screen) {
        if !self.replaying {
            self.bell_pending = true;
        }
    }

    fn set_window_title(&mut self, _: &mut vt100::Screen, title: &[u8]) {
        let decoded = String::from_utf8_lossy(title);
        let cleaned: String = decoded.chars().filter(|c| !c.is_control()).collect();
        self.osc_title = cleaned.trim().to_string();
    }

    fn copy_to_clipboard(&mut self, _: &mut vt100::Screen, _ty: &[u8], data: &[u8]) {
        if self.replaying {
            return;
        }
        if let Some(bytes) = decode_base64(data) {
            if let Ok(text) = String::from_utf8(bytes) {
                self.clipboard_pending = Some(text);
            }
        }
    }

    fn unhandled_csi(
        &mut self,
        _: &mut vt100::Screen,
        i1: Option<u8>,
        i2: Option<u8>,
        params: &[&[u16]],
        c: char,
    ) {
        // DECSCUSR: `CSI Ps SP q` — смена формы курсора из vim/fish/zsh.
        if i1 == Some(b' ') && i2.is_none() && c == 'q' {
            let code = params
                .first()
                .and_then(|group| group.first())
                .copied()
                .unwrap_or(0);
            self.cursor_style_override = match code {
                0 => None,
                1 | 2 => Some(CursorStyle::Block),
                3 | 4 => Some(CursorStyle::Underline),
                5 | 6 => Some(CursorStyle::Bar),
                _ => self.cursor_style_override,
            };
        }
    }
}

/// Подаёт вывод парсеру. После каждой метки запуска команды успевает закрасить
/// её до того, как следующий вывод сдвинет экран (все наши метки кончаются BEL).
fn advance(parser: &mut vt100::Parser<VtCallbacks>, bytes: &[u8], commands: &Commands) {
    for piece in bytes.split_inclusive(|&b| b == 7) {
        parser.process(piece);
        let cb = parser.callbacks_mut();
        let Some(more) = cb.entered.take() else { continue };
        let Some(prompt) = cb.prompt.take() else { continue };
        let line = suggest::keep_colours(parser, &prompt, commands);
        if let Some(line) = line.filter(|_| more) {
            parser.callbacks_mut().earlier = prompt.earlier + &line + "\n";
        }
    }
}

/// Один терминальный сеанс с собственным парсером `vt100`, историей прокрутки и PTY.
pub struct Session {
    pub id: u64,
    pub custom_name: Option<String>,
    pub shell_name: String,
    /// Окно программы вместо терминала.
    pub window: Option<wayland::Pane>,
    pub parser: vt100::Parser<VtCallbacks>,
    pub scrollback_limit: usize,
    raw_log: Vec<u8>,
    pub fd: i32,
    pub pid: i32,
    pub writer_tx: Option<Sender<Vec<u8>>>,
    pub running: bool,
    pub exit_code: Option<i32>,
    /// Inclusive cell indices from the first retained scrollback row, not the viewport.
    pub selection: Option<(usize, usize)>,
    selection_anchor: (usize, usize),
    scroll_accum: f32,
    history: History,
    commands: Commands,
    /// Что показать под именем в списке: программа и папка. См. `describe`.
    pub about: String,
    /// Праздничный снег на первых строках, пока он идёт.
    pub snow: Option<crate::snow::Snow>,
    /// Страница браузера, под окно которой подогнан терминал. Телефон его размер пока не меняет.
    pub held: Option<u64>,
}

/// Имя программы из `/proc/PID/cmdline`. Программы Arch запускает `ld-linux`, их имя стоит дальше.
pub(crate) fn program(cmdline: &[u8]) -> Option<String> {
    let mut args = cmdline.split(|&b| b == 0).filter_map(|a| std::str::from_utf8(a).ok());
    let base = |path: &str| path.rsplit('/').next().unwrap_or(path).trim_start_matches('-').to_string();
    let mut name = base(args.next()?);
    if name.starts_with("ld-linux") {
        name = loop {
            match args.next()? {
                "--argv0" => break base(args.next()?),
                "--library-path" | "--preload" | "--inhibit-rpath" | "--audit" => _ = args.next(),
                arg if arg.starts_with("--") => {}
                path => break base(path),
            }
        };
    }
    (!name.is_empty()).then_some(name)
}

impl Session {
    /// Создаёт новый сеанс заданного размера сетки и глубины scrollback.
    pub fn new(id: u64, rows: u16, cols: u16, scrollback_limit: usize) -> Self {
        let parser = vt100::Parser::new_with_callbacks(
            rows.max(2),
            cols.max(2),
            scrollback_limit,
            VtCallbacks::default(),
        );
        Self {
            id,
            custom_name: None,
            shell_name: "bash".to_string(),
            window: None,
            parser,
            scrollback_limit,
            raw_log: Vec::with_capacity(16384),
            fd: -1,
            pid: 0,
            writer_tx: None,
            running: false,
            exit_code: None,
            selection: None,
            selection_anchor: (0, 0),
            scroll_accum: 0.0,
            history: Default::default(),
            commands: Default::default(),
            about: String::new(),
            snow: None,
            held: None,
        }
    }

    /// Привязывает запущенный PTY к сеансу.
    pub fn attach_pty(&mut self, spawned: pty::PtySpawned) {
        self.fd = spawned.fd;
        self.pid = spawned.pid;
        self.shell_name = spawned.shell_name;
        self.writer_tx = Some(spawned.writer_tx);
        self.running = true;
        self.exit_code = None;
    }

    /// Имя сеанса для списка в шторке (пользовательское имя или имя процесса).
    pub fn display_name(&self) -> &str {
        if let Some(custom) = &self.custom_name {
            if !custom.trim().is_empty() {
                return custom.trim();
            }
        }
        &self.shell_name
    }

    /// Текущий OSC-заголовок окна (`OSC 0` / `OSC 2`).
    pub fn osc_title(&self) -> &str {
        &self.parser.callbacks().osc_title
    }

    /// Эффективный стиль курсора (с учётом `DECSCUSR`, если приложение переопределило его).
    pub fn effective_cursor_style(&self, config_default: CursorStyle) -> CursorStyle {
        self.parser
            .callbacks()
            .cursor_style_override
            .unwrap_or(config_default)
    }

    /// Подаёт порцию байтов из PTY в `vt100::Parser` и возвращает `(bell_triggered, osc52_clipboard)`.
    pub fn feed(&mut self, bytes: &[u8]) -> (bool, Option<String>) {
    let _p = crate::prof::scope("vt.feed");
        if bytes.is_empty() {
            return (false, None);
        }
        let alternate = self.parser.screen().alternate_screen();
        advance(&mut self.parser, bytes, &self.commands);
        if alternate != self.parser.screen().alternate_screen() {
            self.selection = None;
        }
        self.raw_log.extend_from_slice(bytes);
        if self.raw_log.len() > MAX_RAW_LOG_BYTES {
            let mut cut = self.raw_log.len() - MAX_RAW_LOG_BYTES / 2;
            if let Some(nl) = self.raw_log[cut..].iter().position(|&b| b == b'\n') {
                cut += nl + 1;
            }
            self.raw_log.drain(..cut);
        }
        let cb = self.parser.callbacks_mut();
        if std::mem::take(&mut cb.prompt_fresh) {
            self.history = History::load();
            if let Some((path, names)) = cb.shell.take() {
                self.commands.set(&path, &names);
            }
            self.commands.refresh();
            crate::packages::refresh();
        }
        let bell = std::mem::replace(&mut cb.bell_pending, false);
        let clip = cb.clipboard_pending.take();
        (bell, clip)
    }

    /// Помечает сеанс завершённым и выводит итоговую строку статуса.
    pub fn mark_exited(&mut self, code: Option<i32>) {
        self.running = false;
        self.exit_code = code;
        self.writer_tx = None;
        self.fd = -1;
        self.pid = 0;
        let msg = match code {
            Some(0) | None => tr("\r\n[Процесс завершён — нажмите Enter]\r\n", "\r\n[Process finished — press Enter]\r\n").to_string(),
            Some(c) => trf!("\r\n[Процесс завершён (код {c}) — нажмите Enter]\r\n", "\r\n[Process finished (code {c}) — press Enter]\r\n"),
        };
        let _ = self.feed(msg.as_bytes());
    }

    /// Меняет размер терминальной сетки и отправляет `TIOCSWINSZ` в PTY.
    ///
    /// В основном буфере переигрывает `raw_log` для честного reflow длинных строк;
    /// в альтернативном экране (`vim`, `htop`, `tmux`) мгновенно меняет сетку без задержки.
    pub fn resize(&mut self, rows: u16, cols: u16) {
    let _p = crate::prof::scope("vt.resize");
        // A narrow pane can fit fewer than eight columns. Keep room for a wide glyph.
        // vt100 needs a previous row when the cursor wraps and scrolls.
        let rows = rows.clamp(2, 240);
        let cols = cols.clamp(2, 320);
        if self.parser.screen().size() == (rows, cols) {
            return;
        }
        self.selection = None;
        if self.parser.screen().alternate_screen() {
            self.parser.screen_mut().set_size(rows, cols);
        } else {
            let prev_title = self.parser.callbacks().osc_title.clone();
            let prev_cursor = self.parser.callbacks().cursor_style_override;
            let cb = VtCallbacks {
                osc_title: prev_title,
                cursor_style_override: prev_cursor,
                bell_pending: false,
                clipboard_pending: None,
                replaying: true,
                ..Default::default()
            };
            let mut next = vt100::Parser::new_with_callbacks(rows, cols, self.scrollback_limit, cb);
            advance(&mut next, &self.raw_log, &self.commands);
            next.callbacks_mut().replaying = false;
            self.parser = next;
        }
        if self.fd >= 0 {
            pty::resize(self.fd, rows, cols);
        }
    }

    /// Обновляет глубину scrollback при перезагрузке конфигурации.
    pub fn set_scrollback_limit(&mut self, limit: usize) {
        if self.scrollback_limit == limit {
            return;
        }
        self.selection = None;
        self.scrollback_limit = limit;
        if !self.parser.screen().alternate_screen() {
            let (rows, cols) = self.parser.screen().size();
            let prev_title = self.parser.callbacks().osc_title.clone();
            let prev_cursor = self.parser.callbacks().cursor_style_override;
            let cb = VtCallbacks {
                osc_title: prev_title,
                cursor_style_override: prev_cursor,
                bell_pending: false,
                clipboard_pending: None,
                replaying: true,
                ..Default::default()
            };
            let mut next = vt100::Parser::new_with_callbacks(rows, cols, limit, cb);
            advance(&mut next, &self.raw_log, &self.commands);
            next.callbacks_mut().replaying = false;
            self.parser = next;
        }
    }

    /// Отправляет сырые байты в PTY, сбрасывая выделение и возвращая прокрутку вниз.
    /// Сочетание вида `CTRL+SHIFT+Z`. В байтах терминала Shift при Ctrl теряется, а окну он нужен.
    pub fn press_in_window(&mut self, combo: &str) {
        let Some(window) = &self.window else { return };
        let (mut key, mut mods) = (combo, crate::wayland::Mods::default());
        while let Some((name, rest)) = key.split_once('+').filter(|(_, rest)| !rest.is_empty()) {
            match name {
                "CTRL" => mods.ctrl = true,
                "ALT" => mods.alt = true,
                "SHIFT" => mods.shift = true,
                _ => break,
            }
            key = rest;
        }
        let bytes = crate::encode_key_combo(&crate::macro_player::terminal_key(key.into()), false)
            .into_iter()
            .filter_map(|out| if let crate::KeyOutput::Bytes(b) = out { Some(b) } else { None })
            .flatten()
            .collect::<Vec<_>>();
        let mut strokes = crate::wayland::decode(&bytes);
        for s in &mut strokes {
            s.mods.ctrl |= mods.ctrl;
            s.mods.alt |= mods.alt;
            s.mods.shift |= mods.shift;
        }
        crate::wayland::send(crate::wayland::Command::Keys(window.id, strokes));
    }

    pub fn send_bytes(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        if let Some(window) = &self.window {
            return wayland::send(wayland::Command::Keys(window.id, wayland::decode(bytes)));
        }
        self.selection = None;
        self.parser.screen_mut().set_scrollback(0);
        let accepted = suggest::accepts(bytes)
            .then(|| self.suggestion().map(|(_, rest)| rest.into_bytes()))
            .flatten();
        if let Some(tx) = &self.writer_tx {
            let _ = tx.send(accepted.unwrap_or_else(|| bytes.to_vec()));
        }
    }

    /// Цвета набираемой команды по клеткам экрана, по возрастанию.
    pub(crate) fn input_colours(&self) -> Vec<((u16, u16), u32)> {
        let Some(prompt) = &self.parser.callbacks().prompt else { return Vec::new() };
        Input::typing(self.parser.screen(), prompt)
            .map(|input| input.colours(&prompt.earlier, &self.commands))
            .unwrap_or_default()
    }

    /// Место курсора и остаток подсказки.
    pub(crate) fn suggestion(&self) -> Option<((u16, u16), String)> {
        let prompt = self.parser.callbacks().prompt.as_ref().filter(|p| p.earlier.is_empty())?;
        let input = Input::typing(self.parser.screen(), prompt).filter(|i| i.at_end)?;
        Some((self.parser.screen().cursor_position(), suggest::suggest(&input.text, &self.history, &self.commands)?))
    }

    /// Оболочка ждёт команду. Без наших меток этого не узнать, поэтому там всегда «да».
    pub(crate) fn at_prompt(&self) -> bool {
        self.running && (self.shell_name != "Arch" || self.parser.callbacks().prompt.is_some())
    }

    /// Идёт ли команда, запущенная из оболочки. В Arch это видно по меткам, в
    /// обычном Termux терминал отдан группе процессов команды, а не оболочки.
    pub(crate) fn command_running(&self) -> bool {
        if self.window.is_some() || !self.running {
            return false;
        }
        if self.shell_name == "Arch" {
            return self.parser.callbacks().prompt.is_none();
        }
        // SAFETY: `tcgetpgrp` только спрашивает ядро о PTY этого сеанса и отвечает -1, если его нет.
        let front = unsafe { libc::tcgetpgrp(self.fd) };
        front > 0 && front != self.pid
    }

    /// Обновляет `about`. Читает /proc, поэтому зовётся, только пока список на экране.
    pub(crate) fn describe(&mut self) {
        self.about.clear();
        if self.window.is_some() || !self.running {
            return;
        }
        // SAFETY: `tcgetpgrp` только спрашивает ядро о PTY этого сеанса и отвечает -1, если его нет.
        let front = unsafe { libc::tcgetpgrp(self.fd) };
        let busy = self.command_running() && front > 0;
        let dir = busy.then(|| crate::state::cwd(front)).flatten().or_else(|| crate::state::cwd(self.pid));
        // У папки данных два пути, /data/data и /data/user/0, поэтому сравниваем сами папки.
        let place = |path: &std::path::Path| std::fs::metadata(path).ok().map(|m| (m.dev(), m.ino()));
        let home = place(crate::paths::paths().home.as_ref());
        let dir = dir.map(|dir| match dir.file_name() {
            Some(name) if place(&dir) != home => name.to_string_lossy().into_owned(),
            Some(_) => "~".into(),
            None => "/".into(),
        });
        let title = busy.then(|| {
            Some(self.osc_title().to_string()).filter(|t| !t.is_empty())
                .or_else(|| program(&std::fs::read(format!("/proc/{front}/cmdline")).ok()?))
        });
        self.about = title.flatten().into_iter().chain(dir).collect::<Vec<_>>().join(" · ");
    }

    /// Оболочка вышла сама и без ошибки. Такую вкладку, как в Termux, закрываем сразу.
    pub(crate) fn finished_cleanly(&self) -> bool {
        !self.running && matches!(self.exit_code, Some(0 | 130))
    }

    /// Вставляет текст с учётом режима `bracketed paste` (`\x1b[200~..\x1b[201~`).
    pub fn paste_text(&mut self, text: &str) {
        if self.window.is_some() {
            // Общего буфера с окнами ещё нет, поэтому текст набирается клавишами.
            let text: String = text.chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\t')).collect();
            return self.send_bytes(text.as_bytes());
        }
        if text.is_empty() {
            return;
        }
        if self.parser.screen().bracketed_paste() {
            // Защита от инъекции закрывающей последовательности внутри вставляемого буфера.
            let sanitized = text.replace("\x1b[201~", "").replace("\x1b[200~", "");
            let mut out = Vec::with_capacity(sanitized.len() + 12);
            out.extend_from_slice(b"\x1b[200~");
            out.extend_from_slice(sanitized.as_bytes());
            out.extend_from_slice(b"\x1b[201~");
            self.send_bytes(&out);
        } else {
            let normalized = text.replace("\r\n", "\r").replace('\n', "\r");
            self.send_bytes(normalized.as_bytes());
        }
    }

    /// Полный сброс терминального состояния (`RIS`, `ESC c`).
    pub fn reset_terminal(&mut self) {
        self.selection = None;
        self.parser.screen_mut().set_scrollback(0);
        self.parser.process(b"\x1bc");
    }

    /// Посылает `SIGHUP` группе процессов текущего сеанса.
    pub fn kill_process(&self) {
        if self.running && self.pid > 0 {
            // SAFETY: `self.pid > 0` — PID дочернего процесса сеанса (лидера группы после `setsid`).
            unsafe {
                if libc::kill(-self.pid, libc::SIGHUP) < 0 {
                    libc::kill(self.pid, libc::SIGHUP);
                }
            }
        }
    }

    /// Активен ли в текущем экране режим отчёта о событиях мыши.
    pub fn mouse_reporting_active(&self) -> bool {
        self.parser.screen().mouse_protocol_mode() != MouseProtocolMode::None
    }

    /// Кодирует и отправляет событие мыши в PTY, если режим мыши включён приложением.
    pub fn report_mouse(&mut self, kind: MouseReportKind, mods: u8, row: u16, col: u16) -> bool {
        let screen = self.parser.screen();
        let mode = screen.mouse_protocol_mode();
        if mode == MouseProtocolMode::None {
            return false;
        }
        let encoding = screen.mouse_protocol_encoding();
        let Some(seq) = encode_mouse_sequence(mode, encoding, kind, mods, row, col) else {
            return false;
        };
        if let Some(tx) = &self.writer_tx {
            let _ = tx.send(seq);
        }
        true
    }

    /// Колесо или палец над терминалом, `lines > 0` — вверх. Программа с мышью получает колесо,
    /// программа на весь экран — стрелки, иначе листается история. `true` — нужна перерисовка.
    pub fn wheel(&mut self, lines: f32, mods: u8, row: u16, col: u16) -> bool {
        /// На сколько строк программы прокручивают за один щелчок колеса.
        const NOTCH: i32 = 3;
        let mouse = self.mouse_reporting_active();
        let screen = self.parser.screen();
        if !mouse && !screen.alternate_screen() {
            return self.scroll_lines(lines);
        }
        let arrow = match (lines > 0.0, screen.application_cursor()) {
            (true, false) => "\x1b[A",
            (true, true) => "\x1bOA",
            (false, false) => "\x1b[B",
            (false, true) => "\x1bOB",
        };
        self.scroll_accum += lines;
        let unit = if mouse { NOTCH } else { 1 };
        let steps = self.scroll_accum as i32 / unit;
        self.scroll_accum -= (steps * unit) as f32;
        let kind = if steps > 0 { MouseReportKind::WheelUp } else { MouseReportKind::WheelDown };
        if mouse {
            for _ in 0..steps.unsigned_abs() {
                self.report_mouse(kind, mods, row, col);
            }
        } else if steps != 0 {
            if let Some(tx) = &self.writer_tx {
                let _ = tx.send(arrow.repeat(steps.unsigned_abs() as usize).into_bytes());
            }
        }
        false
    }

    /// Прокручивает историю на дробное число строк (`> 0` — вверх в историю, `< 0` — вниз к курсору).
    pub fn scroll_lines(&mut self, delta_lines: f32) -> bool {
        self.scroll_accum += delta_lines;
        let step = self.scroll_accum.trunc() as i32;
        if step == 0 {
            return false;
        }
        self.scroll_accum -= step as f32;
        self.scroll_rows(step)
    }

    fn scroll_rows(&mut self, step: i32) -> bool {
        let screen = self.parser.screen_mut();
        let prev = screen.scrollback();
        screen.set_scrollback(prev.saturating_add_signed(step as isize));
        screen.scrollback() != prev
    }

    pub fn scroll_selection(&mut self, step: i32, idx: usize) -> bool {
        if self.selection.is_none() || !self.scroll_rows(step) {
            return false;
        }
        self.extend_selection_to(idx);
        true
    }

    /// Возвращает текущую и максимальную доступную глубину прокрутки `(current_offset, max_offset)`.
    pub fn scrollback_metrics(&mut self) -> (usize, usize) {
    let _p = crate::prof::scope("gfx.scrollmeta");
        let current = self.parser.screen().scrollback();
        self.parser.screen_mut().set_scrollback(usize::MAX);
        let max_scroll = self.parser.screen().scrollback();
        self.parser.screen_mut().set_scrollback(current);
        (current, max_scroll)
    }

    pub fn viewport_start(&mut self) -> usize {
        let (offset, history) = self.scrollback_metrics();
        (history - offset) * usize::from(self.parser.screen().size().1)
    }

    /// Read the range in screen-sized chunks, restoring the user's scroll position.
    pub fn selected_text(&mut self) -> String {
        let Some((start, end)) = self.selection else {
            return String::new();
        };
        let (saved, history) = self.scrollback_metrics();
        let screen = self.parser.screen_mut();
        let (rows, cols) = screen.size();
        let width = usize::from(cols);
        let end = end.min((history + usize::from(rows)) * width - 1);
        let mut row = start / width;
        let mut col = (start % width) as u16;
        let mut text = String::new();
        while row <= end / width {
            let top = row.min(history);
            screen.set_scrollback(history - top);
            let last = (end / width).min(top + usize::from(rows) - 1);
            let final_row = last == end / width;
            let last_col = if final_row {
                (end % width + 1) as u16
            } else {
                cols
            };
            let bottom = (last - top) as u16;
            text.push_str(&screen.contents_between((row - top) as u16, col, bottom, last_col));
            if !final_row && !screen.row_wrapped(bottom) {
                text.push('\n');
            }
            row = last + 1;
            col = 0;
        }
        screen.set_scrollback(saved);
        text
    }

    pub fn select_all(&mut self) {
        let (_, history) = self.scrollback_metrics();
        let (rows, cols) = self.parser.screen().size();
        let total = (history + usize::from(rows)) * usize::from(cols);
        self.selection_anchor = (0, total.saturating_sub(1));
        self.selection = Some(self.selection_anchor);
    }

    /// Находит границы непробельного слова вокруг индекса ячейки `idx` (с учётом переноса строк).
    pub fn word_bounds_at(&self, idx: usize) -> (usize, usize) {
        let screen = self.parser.screen();
        let (rows, cols) = screen.size();
        let c = cols.max(1) as usize;
        let limit = rows as usize * c;
        if limit == 0 {
            return (0, 0);
        }
        let idx = idx.min(limit - 1);
        let occupied = |j: usize| {
            screen
                .cell((j / c) as u16, (j % c) as u16)
                .is_some_and(|v| v.is_wide_continuation() || !v.contents().trim().is_empty())
        };
        // Допуск в 1 ячейку по горизонтали внутри той же строки для неточного касания пальцем.
        let pos = if occupied(idx) {
            idx
        } else if idx % c > 0 && occupied(idx - 1) {
            idx - 1
        } else if idx % c + 1 < c && occupied(idx + 1) {
            idx + 1
        } else {
            idx
        };

        let mut a = pos;
        let mut b = pos;
        if occupied(pos) {
            while a > 0 && (a % c != 0 || screen.row_wrapped((a / c - 1) as u16)) && occupied(a - 1)
            {
                a -= 1;
            }
            while b + 1 < limit
                && (b % c + 1 < c || screen.row_wrapped((b / c) as u16))
                && occupied(b + 1)
            {
                b += 1;
            }
        }
        (a, b)
    }

    /// Начинает выделение слова по долгому нажатию или двойному тапу.
    pub fn select_word_at(&mut self, idx: usize) {
        let (a, b) = self.word_bounds_at(idx);
        let (saved, history) = self.scrollback_metrics();
        let (rows, cols) = self.parser.screen().size();
        let width = usize::from(cols);
        let page = usize::from(rows) * width;
        let stride = usize::from(rows) - 1;
        let base = (history - saved) * width;
        let (mut first, mut last) = (base + a, base + b);
        // Overlap one row so word_bounds_at can check the wrap flag and
        // whitespace at the seam, including a word longer than a whole pane.
        let mut top = history - saved;
        while top > 0 && first == top * width {
            top = top.saturating_sub(stride);
            self.parser.screen_mut().set_scrollback(history - top);
            let prev = self.word_bounds_at(first - top * width).0;
            first = first.min(top * width + prev);
        }
        top = history - saved;
        while top < history && last + 1 == top * width + page {
            top = (top + stride).min(history);
            self.parser.screen_mut().set_scrollback(history - top);
            let next = self.word_bounds_at(last - top * width).1;
            last = last.max(top * width + next);
        }
        self.parser.screen_mut().set_scrollback(saved);
        self.selection_anchor = (first, last);
        self.selection = Some(self.selection_anchor);
    }

    /// Начинает выделение мышью с одной ячейки.
    pub fn select_from(&mut self, idx: usize) {
        self.selection_anchor = (usize::MAX, 0);
        self.extend_selection_to(idx);
        self.selection_anchor = self.selection.unwrap_or_default();
    }

    /// Выделяет строку целиком вместе с её продолжениями.
    pub fn select_line_at(&mut self, idx: usize) {
        let base = self.viewport_start();
        let screen = self.parser.screen();
        let (rows, cols) = screen.size();
        let width = usize::from(cols);
        let mut first = (idx / width).min(usize::from(rows) - 1) as u16;
        let mut last = first;
        while first > 0 && screen.row_wrapped(first - 1) {
            first -= 1;
        }
        while last + 1 < rows && screen.row_wrapped(last) {
            last += 1;
        }
        self.selection_anchor = (base + usize::from(first) * width, base + (usize::from(last) + 1) * width - 1);
        self.selection = Some(self.selection_anchor);
    }

    /// Keep the opposite endpoint fixed, even when the moving end crosses it.
    pub fn grab_selection_handle(&mut self, start: bool) {
        if let Some((a, b)) = self.selection {
            let fixed = if start { b } else { a };
            self.selection_anchor = (fixed, fixed);
        }
    }

    pub fn extend_selection_to(&mut self, idx: usize) {
        let (rows, cols) = self.parser.screen().size();
        let width = usize::from(cols);
        let idx = idx.min(usize::from(rows) * width - 1);
        let base = self.viewport_start();
        let cell = self
            .parser
            .screen()
            .cell((idx / width) as u16, (idx % width) as u16);
        let first = idx.saturating_sub(usize::from(cell.is_some_and(|c| c.is_wide_continuation())));
        let last = idx + usize::from(cell.is_some_and(|c| c.is_wide()));
        let (a, b) = self.selection_anchor;
        self.selection = Some((a.min(base + first), b.max(base + last)));
    }

    fn occupied(&self, idx: usize) -> bool {
        let screen = self.parser.screen();
        let c = usize::from(screen.size().1.max(1));
        screen
            .cell((idx / c) as u16, (idx % c) as u16)
            .is_some_and(|v| v.is_wide_continuation() || !v.contents().trim().is_empty())
    }

    /// Проверяет, находится ли под ячейкой `idx` кликабельная `http(s)://` ссылка.
    pub fn url_at_cell(&self, idx: usize) -> Option<String> {
        let screen = self.parser.screen();
        let (rows, cols) = screen.size();
        let c = cols.max(1) as usize;
        let limit = rows as usize * c;
        if idx >= limit {
            return None;
        }
        if let Some(uri) = self.parser.callbacks().links.at(screen, (idx / c) as u16, (idx % c) as u16) {
            return Some(uri.to_string());
        }
        let cell_occupied = screen
            .cell((idx / c) as u16, (idx % c) as u16)
            .is_some_and(|v| v.is_wide_continuation() || !v.contents().trim().is_empty());
        if !cell_occupied {
            return None;
        }
        let (mut a, mut b) = self.word_bounds_at(idx);
        // Программы на весь экран переносят длинную ссылку сами, без пометки о переносе.
        // Если слово дошло до края, а следующая строка начинается не с новой ссылки, это одно слово.
        let continues = |start: usize| {
            let text = screen.contents_between((start / c) as u16, 0, (start / c) as u16, c as u16);
            continues_url(&text)
        };
        while a > 0 && a % c == 0 && continues(a) && self.occupied(a - 1) {
            a = self.word_bounds_at(a - 1).0;
        }
        while (b + 1) % c == 0 && b + 1 < limit && continues(b + 1) {
            b = self.word_bounds_at(b + 1).1;
        }
        let token = screen.contents_between(
            (a / c) as u16,
            (a % c) as u16,
            (b / c) as u16,
            (b % c + 1) as u16,
        );
        clean_url_token(&token.replace('\n', ""))
    }

    /// Собирает весь текст сеанса (история + видимый экран) со склейкой перенесённых строк.
    pub fn extract_transcript(&mut self) -> String {
    let _p = crate::prof::scope("vt.transcript");
        let saved = self.parser.screen().scrollback();
        self.parser.screen_mut().set_scrollback(usize::MAX);
        let max_off = self.parser.screen().scrollback();
        let (rows, cols) = self.parser.screen().size();
        let step = rows.max(1) as usize;
        let mut text = String::new();

        let mut off = max_off;
        loop {
            self.parser.screen_mut().set_scrollback(off);
            let count = if off == 0 {
                rows
            } else {
                rows.min(off as u16)
            };
            let screen = self.parser.screen();
            for (r, line) in screen.rows(0, cols).take(count as usize).enumerate() {
                if screen.row_wrapped(r as u16) {
                    text.push_str(&line);
                } else {
                    text.push_str(line.trim_end());
                    text.push('\n');
                }
            }
            if off == 0 {
                break;
            }
            off = off.saturating_sub(step);
        }
        self.parser.screen_mut().set_scrollback(saved);

        while text.ends_with("\n\n") {
            text.pop();
        }
        text
    }

    /// Извлекает уникальные `http(s)://` ссылки из истории и экрана (сначала самые свежие, до 50 шт.).
    pub fn extract_urls(&mut self) -> Vec<String> {
    let _p = crate::prof::scope("vt.urls");
        let cols = usize::from(self.parser.screen().size().1.max(1));
        // Ссылку, которую программа перенесла сама, склеиваем так же, как в `url_at_cell`.
        let mut transcript = String::new();
        let mut joins = false;
        for line in self.extract_transcript().lines() {
            if !transcript.is_empty() && !(joins && continues_url(line)) {
                transcript.push('\n');
            }
            transcript.push_str(line);
            let word = transcript.rsplit(char::is_whitespace).next().unwrap_or("");
            joins = !line.is_empty() && line.chars().count() % cols == 0 && word.contains("http");
        }
        let mut found: Vec<String> = Vec::new();
        for token in transcript.split(|ch: char| ch.is_whitespace() || "<>\"'`()[]{}".contains(ch))
        {
            if let Some(url) = clean_url_token(token) {
                if let Some(pos) = found.iter().position(|u| u == &url) {
                    found.remove(pos);
                }
                found.push(url);
            }
        }
        for (_, uri) in &self.parser.callbacks().links.seen {
            if !found.contains(uri) {
                found.push(uri.clone());
            }
        }
        found.reverse();
        found.truncate(50);
        found
    }
}

/// Менеджер до `MAX_SESSIONS` параллельных сеансов терминала.
pub struct SessionManager {
    sessions: Vec<Session>,
    active: usize,
    next_id: u64,
}

impl SessionManager {
    /// Создаёт пустой менеджер сеансов.
    pub fn new() -> Self {
        Self {
            sessions: Vec::with_capacity(MAX_SESSIONS),
            active: 0,
            next_id: 1,
        }
    }

    /// Количество открытых сеансов.
    pub fn len(&self) -> usize {
        self.sessions.len()
    }

    /// Пуст ли список сеансов.
    pub fn is_empty(&self) -> bool {
        self.sessions.is_empty()
    }

    /// Достигнут ли лимит `MAX_SESSIONS`. Окна программ терминалам не мешают.
    pub fn is_full(&self) -> bool {
        self.sessions.iter().filter(|s| s.window.is_none()).count() >= MAX_SESSIONS
    }

    /// Вкладка для окна программы. У окон свой предел, такой же, как у терминалов.
    pub fn add_window(&mut self, window: wayland::Pane) -> Option<u64> {
        if self.sessions.iter().filter(|s| s.window.is_some()).count() >= MAX_SESSIONS {
            return None;
        }
        let id = self.next_id;
        self.next_id += 1;
        let mut session = Session::new(id, 24, 80, 0);
        (session.running, session.window) = (true, Some(window));
        self.sessions.push(session);
        self.active = self.sessions.len() - 1;
        Some(id)
    }

    /// Индекс активного сеанса.
    pub fn active_index(&self) -> usize {
        self.active
    }

    /// Ссылка на активный сеанс.
    pub fn active(&self) -> Option<&Session> {
        self.sessions.get(self.active)
    }

    /// Изменяемая ссылка на активный сеанс.
    pub fn active_mut(&mut self) -> Option<&mut Session> {
        self.sessions.get_mut(self.active)
    }

    /// Ссылка на сеанс по индексу в списке.
    pub fn get(&self, index: usize) -> Option<&Session> {
        self.sessions.get(index)
    }

    /// Изменяемая ссылка на сеанс по индексу в списке.
    pub fn get_mut(&mut self, index: usize) -> Option<&mut Session> {
        self.sessions.get_mut(index)
    }

    /// Место сеанса в списке.
    pub fn index_of(&self, id: u64) -> Option<usize> {
        self.sessions.iter().position(|s| s.id == id)
    }

    /// Ссылка на сеанс по уникальному `id`.
    pub fn by_id(&self, id: u64) -> Option<&Session> {
        self.sessions.iter().find(|s| s.id == id)
    }

    /// Изменяемая ссылка на сеанс по уникальному `id` (безопасна для фоновых потоков чтения PTY).
    pub fn by_id_mut(&mut self, id: u64) -> Option<&mut Session> {
        self.sessions.iter_mut().find(|s| s.id == id)
    }

    /// Список всех уникальных `id` открытых сеансов.
    pub fn session_ids(&self) -> Vec<u64> {
        self.sessions.iter().map(|s| s.id).collect()
    }

    /// Итератор по всем сеансам.
    pub fn iter_mut(&mut self) -> std::slice::IterMut<'_, Session> {
        self.sessions.iter_mut()
    }

    /// Создаёт новый сеанс, делает его активным и возвращает его уникальный `id`.
    pub fn add_session(&mut self, rows: u16, cols: u16, scrollback_limit: usize) -> Option<u64> {
        if self.is_full() {
            return None;
        }
        let id = self.next_id;
        self.next_id += 1;
        let session = Session::new(id, rows, cols, scrollback_limit);
        self.sessions.push(session);
        self.active = self.sessions.len() - 1;
        Some(id)
    }

    /// Создаёт новый сеанс без переключения активного (используется при сплите панели).
    pub fn add_session_inactive(
        &mut self,
        rows: u16,
        cols: u16,
        scrollback_limit: usize,
    ) -> Option<u64> {
        if self.is_full() {
            return None;
        }
        let id = self.next_id;
        self.next_id += 1;
        let session = Session::new(id, rows, cols, scrollback_limit);
        self.sessions.push(session);
        Some(id)
    }

    /// Переключает активный сеанс по индексу.
    pub fn switch_to(&mut self, index: usize) -> bool {
        if index < self.sessions.len() {
            self.active = index;
            true
        } else {
            false
        }
    }

    /// Переключает активный сеанс по уникальному `id`.
    pub fn switch_to_id(&mut self, id: u64) -> bool {
        if let Some(idx) = self.sessions.iter().position(|s| s.id == id) {
            self.active = idx;
            true
        } else {
            false
        }
    }

    /// Переключает на следующий/предыдущий сеанс по кругу.
    pub fn cycle(&mut self, forward: bool) {
        let len = self.sessions.len();
        if len <= 1 {
            return;
        }
        self.active = if forward {
            (self.active + 1) % len
        } else {
            (self.active + len - 1) % len
        };
    }

    /// Закрывает сеанс по индексу (посылая `SIGHUP`, если процесс ещё жив).
    pub fn close_at(&mut self, index: usize) -> bool {
        if index >= self.sessions.len() {
            return false;
        }
        let removed = self.sessions.remove(index);
        removed.kill_process();
        if self.sessions.is_empty() {
            self.active = 0;
        } else if self.active >= self.sessions.len() {
            self.active = self.sessions.len() - 1;
        } else if index < self.active {
            self.active -= 1;
        }
        true
    }

    /// Забывает все сеансы. Номера не повторяются: потоки старых сеансов могут ещё дочитывать вывод.
    pub fn clear(&mut self) {
        self.kill_all();
        self.sessions.clear();
        self.active = 0;
    }

    /// Завершает все живые процессы при полном выходе из приложения.
    pub fn kill_all(&mut self) {
        for s in &self.sessions {
            s.kill_process();
        }
    }

    /// Формирует снимки строк сеансов для левой шторки `ui_chrome::render_drawer`.
    pub fn views(&self) -> Vec<SessionEntryView> {
        self.sessions
            .iter()
            .enumerate()
            .map(|(index, s)| SessionEntryView {
                index,
                id: s.id,
                name: s.display_name().to_string(),
                about: s.about.clone(),
                window: s.window.is_some(),
                active: index == self.active,
                running: s.running,
                exit_code: s.exit_code,
                pane_badge: None,
                pane_id: None,
            })
            .collect()
    }
}

/// Кодирует событие мыши в соответствии с `MouseProtocolMode` и `MouseProtocolEncoding`.
pub fn encode_mouse_sequence(
    mode: MouseProtocolMode,
    encoding: MouseProtocolEncoding,
    kind: MouseReportKind,
    mods: u8,
    row: u16,
    col: u16,
) -> Option<Vec<u8>> {
    use MouseProtocolMode as Mode;
    let wanted = match kind {
        MouseReportKind::Down(_) | MouseReportKind::WheelUp | MouseReportKind::WheelDown => mode != Mode::None,
        MouseReportKind::Up(_) => !matches!(mode, Mode::None | Mode::Press),
        MouseReportKind::Drag(_) => matches!(mode, Mode::ButtonMotion | Mode::AnyMotion),
        MouseReportKind::Hover => mode == Mode::AnyMotion,
    };
    if !wanted {
        return None;
    }
    let sgr = encoding == MouseProtocolEncoding::Sgr;
    let code = match kind {
        MouseReportKind::Down(b) => b,
        MouseReportKind::Drag(b) => 32 + b,
        MouseReportKind::Up(b) if sgr => b,
        MouseReportKind::Up(_) => 3,
        MouseReportKind::Hover => 35,
        MouseReportKind::WheelUp => 64,
        MouseReportKind::WheelDown => 65,
    } | mods;
    let (x, y) = (u32::from(col) + 1, u32::from(row) + 1);
    if sgr {
        let end = if matches!(kind, MouseReportKind::Up(_)) { 'm' } else { 'M' };
        return Some(format!("\x1b[<{code};{x};{y}{end}").into_bytes());
    }
    let utf8 = encoding == MouseProtocolEncoding::Utf8;
    if x.max(y) > if utf8 { 2015 } else { 223 } {
        return None;
    }
    let mut out = vec![0x1b, b'[', b'M', 32 + code];
    for coord in [32 + x, 32 + y] {
        if utf8 {
            out.extend(char::from_u32(coord)?.encode_utf8(&mut [0; 4]).bytes());
        } else {
            out.push(coord as u8);
        }
    }
    Some(out)
}

/// Может ли строка быть продолжением ссылки с предыдущей.
fn continues_url(line: &str) -> bool {
    !line.starts_with("http://")
        && !line.starts_with("https://")
        && line.starts_with(|ch: char| ch.is_ascii_alphanumeric() || "-._~:/?#[]@!$&'()*+,;=%".contains(ch))
}

fn clean_url_token(raw: &str) -> Option<String> {
    let start = [raw.find("https://"), raw.find("http://")]
        .into_iter()
        .flatten()
        .min()?;
    let slice = &raw[start..];
    let end_trimmed = slice.trim_end_matches(|ch: char| ".,;:!?)]}>\"'`".contains(ch));
    if end_trimmed.len() > "https://a.b".len() - 1 {
        Some(end_trimmed.to_string())
    } else {
        None
    }
}

pub fn decode_base64(input: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut acc = 0u32;
    let mut bits = 0u8;
    for &b in input {
        if b.is_ascii_whitespace() || b == b'=' {
            continue;
        }
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(val);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((acc >> bits) & 0xFF) as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entered_command_keeps_its_colours_in_scrollback_and_after_resize() {
        const PS1: &str = "~ › \x1b]133;B\x07";
        const PS2: &str = "\x1b]133;C;k=s\x07› \x1b]133;B;k=s\x07";
        let mut s = Session::new(1, 3, 20, 50);
        s.feed(format!("{PS1}ls -a").as_bytes());
        assert_eq!(s.input_colours().len(), 4);
        s.feed("\r\n\x1b]133;C\x07out1\r\nout2\r\nout3\r\n".as_bytes());
        s.feed(format!("{PS1}echo 'a\r\n{PS2}b' c").as_bytes());
        let quoted: Vec<_> = s.input_colours().iter().map(|c| c.1).collect();
        assert_eq!(quoted, [0xf9e2af, 0xf9e2af]);
        for cols in [20, 30] {
            s.resize(3, cols);
            s.parser.screen_mut().set_scrollback(3);
            let colour = |row, col| s.parser.screen().cell(row, col).unwrap().fgcolor();
            assert_eq!(colour(0, 4), vt100::Color::Rgb(0xa6, 0xe3, 0xa1));
            assert_eq!(colour(0, 7), vt100::Color::Rgb(0xfa, 0xb3, 0x87));
            assert_eq!(colour(1, 0), vt100::Color::Default);
            s.parser.screen_mut().set_scrollback(0);
        }
    }

    #[test]
    fn unknown_command_is_red_only_after_bash_reports_names() {
        let mut s = Session::new(1, 3, 20, 50);
        s.feed("› \x1b]133;B\x07lss".as_bytes());
        assert_eq!(s.input_colours()[0].1, 0xa6e3a1);
        s.feed("\x15\r\n\x1b]7777;garch;/data/data/com.termux/files/usr/bin:/x;ll\x07› \x1b]133;B\x07lss_nope".as_bytes());
        assert!(!s.commands.known("lss_nope") || !std::path::Path::new("/data/data/com.termux/files/usr/bin").exists());
    }

    #[test]
    fn long_press_follows_a_wrapped_word_past_both_edges() {
        let mut s = Session::new(1, 2, 5, 50);
        s.feed(b"left abcdefghijklmnopqrstuvwxyz end");
        assert!(s.scroll_lines(2.));
        s.select_word_at(3);
        assert_eq!(s.selected_text(), "abcdefghijklmnopqrstuvwxyz");
        assert_eq!(s.parser.screen().scrollback(), 2);
    }

    #[test]
    fn copy_across_viewports_preserves_wraps_and_scroll_position() {
        let mut s = Session::new(1, 2, 5, 100);
        s.feed("start\r\nabcdefghijklm\r\n\r\nконец".as_bytes());
        let (_, history) = s.scrollback_metrics();
        assert_eq!(history, 4);
        s.select_word_at(5);
        assert_eq!(s.selected_text(), "конец");
        s.grab_selection_handle(true);
        assert!(s.scroll_selection(2, 0));
        assert_eq!(s.selected_text(), "fghijklm\n\nконец");
        assert!(s.scroll_selection(50, 1));
        assert!(!s.scroll_selection(1, 1));
        assert_eq!(s.selected_text(), "tart\nabcdefghijklm\n\nконец");
        assert_eq!(s.parser.screen().scrollback(), history);
        assert!(s.scroll_lines(-2.));
        assert_eq!(s.selected_text(), "tart\nabcdefghijklm\n\nконец");
        assert_eq!(s.parser.screen().scrollback(), 2);
        s.select_all();
        assert_eq!(s.selected_text(), "start\nabcdefghijklm\n\nконец");
        assert_eq!(s.parser.screen().scrollback(), 2);
        s.send_bytes(b"z");
        assert!(s.selection.is_none());
        assert!(!s.scroll_selection(1, 0));
    }

    #[test]
    fn extend_down_through_history_and_cross_the_fixed_end() {
        let mut s = Session::new(1, 2, 6, 100);
        s.feed("zero\r\none\r\ntwo\r\n界three".as_bytes());
        assert!(s.scroll_lines(100.));
        s.select_word_at(6);
        assert!(s.scroll_selection(-1, 8));
        assert_eq!(s.selected_text(), "one\ntwo");
        s.grab_selection_handle(false);
        assert!(s.scroll_selection(-1, 6));
        assert_eq!(s.selected_text(), "one\ntwo\n界");
        assert!(s.scroll_selection(-1, 6));
        assert_eq!(s.selected_text(), "one\ntwo\n界three");
        assert!(!s.scroll_selection(-1, 6));
        assert!(s.scroll_selection(99, 2));
        assert_eq!(s.selected_text(), "ro\no");
        s.resize(3, 7);
        assert!(s.selection.is_none());
    }

    #[test]
    fn osc_title_bell_decscusr_and_osc52_work_and_suppress_on_resize_replay() {
        let mut s = Session::new(1, 24, 40, 200);
        let (bell, clip) = s.feed(
            b"\x1b]2;u0_a318@localhost: ~/god-termux\x07\x1b[5 q\x1b]52;c;SGVsbG8=\x07hello\x07",
        );
        assert!(bell, "literal BEL outside OSC must trigger bell");
        assert_eq!(clip.as_deref(), Some("Hello"));
        assert_eq!(s.osc_title(), "u0_a318@localhost: ~/god-termux");
        assert_eq!(
            s.effective_cursor_style(CursorStyle::Block),
            CursorStyle::Bar
        );

        // Resize replays raw_log without re-firing bell or OSC 52 clipboard.
        s.resize(24, 20);
        assert_eq!(s.osc_title(), "u0_a318@localhost: ~/god-termux");
        assert_eq!(
            s.effective_cursor_style(CursorStyle::Block),
            CursorStyle::Bar
        );
        assert!(!s.parser.callbacks().bell_pending);
        assert!(s.parser.callbacks().clipboard_pending.is_none());
    }

    #[test]
    fn narrow_split_reflows_instead_of_hiding_columns() {
        let mut s = Session::new(1, 24, 80, 100);
        s.feed("ab界cd".as_bytes());
        s.resize(2, 4);
        assert_eq!(s.parser.screen().size(), (2, 4));
        assert_eq!(s.parser.screen().cell(1, 0).unwrap().contents(), "c");
        s.resize(1, 2);
        s.feed("界\r\n".as_bytes());
        assert_eq!(s.parser.screen().size(), (2, 2));
        s.resize(24, 80);
        assert!(s.parser.screen().contents().contains("ab界cd"));
    }

    #[test]
    fn wrapped_urls_extracted_across_narrow_columns() {
        let mut s = Session::new(1, 10, 20, 100);
        s.feed(b"Visit https://github.com/zed-industries/zed/releases/tag/v0.170.0, now!\r\n");
        let urls = s.extract_urls();
        assert_eq!(
            urls,
            vec!["https://github.com/zed-industries/zed/releases/tag/v0.170.0"]
        );
        // Cell inside wrapped URL resolves the entire URL on single tap.
        assert_eq!(
            s.url_at_cell(10).as_deref(),
            Some("https://github.com/zed-industries/zed/releases/tag/v0.170.0")
        );
    }

    #[test]
    fn urls_wrapped_by_the_program_itself_are_one_url() {
        // So agy draws its sign-in page: every row on its own, no wrap flag.
        let url = "https://accounts.test/o/oauth2/auth?client_id=88-36trc&redirect_uri=https%3A%2F%2Fa.test%2Fcb&state=YL_q7is";
        let mut s = Session::new(1, 12, 30, 100);
        s.feed(b"\x1b[?1049h\x1b[H If not:\r\n\r\n");
        for part in url.as_bytes().chunks(30) {
            s.feed(part);
            s.feed(b"\r\n");
        }
        s.feed(b"\r\n Copy it\r\nhttps://second.test/abcdefghij\r\nhttps://third.test/x");
        for idx in [2 * 30, 3 * 30 + 7, 4 * 30 + 29, 5 * 30 + 3] {
            assert_eq!(s.url_at_cell(idx).as_deref(), Some(url), "cell {idx}");
        }
        assert_eq!(s.url_at_cell(2), None);
        assert_eq!(s.url_at_cell(7 * 30 + 1), None);
        assert_eq!(s.url_at_cell(8 * 30 + 4).as_deref(), Some("https://second.test/abcdefghij"));
        assert_eq!(s.url_at_cell(9 * 30 + 4).as_deref(), Some("https://third.test/x"));
        assert_eq!(s.extract_urls(), ["https://third.test/x", "https://second.test/abcdefghij", url]);
    }

    #[test]
    fn links_behind_words_open() {
        let mut s = Session::new(1, 6, 40, 100);
        // The style changes inside the link, and one program closes and reopens it there.
        s.feed("a \x1b]8;;https://a.test/?x=1;y=2\x07→ Click\x1b[4m \x1b[mhere\x1b]8;;\x07 end\r\n".as_bytes());
        s.feed(b"\x1b]8;id=1;https://b.test/\x1b\\one\x1b]8;id=1;https://b.test/\x1b\\ two\x1b]8;;\x1b\\ two\r\n");
        s.feed(b"\x1b]8;;file:///etc/passwd\x07local\x1b]8;;\x07\r\n");
        assert_eq!(s.url_at_cell(0), None);
        for idx in [2, 5, 9, 13] {
            assert_eq!(s.url_at_cell(idx).as_deref(), Some("https://a.test/?x=1;y=2"), "cell {idx}");
        }
        assert_eq!(s.url_at_cell(15), None);
        assert_eq!(s.url_at_cell(40 + 1).as_deref(), Some("https://b.test/"));
        assert_eq!(s.url_at_cell(40 + 5).as_deref(), Some("https://b.test/"));
        assert_eq!(s.url_at_cell(40 + 9), None);
        assert_eq!(s.url_at_cell(80 + 1), None);
        assert_eq!(s.extract_urls(), ["https://b.test/", "https://a.test/?x=1;y=2"]);
        // Still there after scrolling and a new width.
        s.feed(b"1\r\n2\r\n3\r\n4\r\n5\r\n");
        s.resize(6, 50);
        s.parser.screen_mut().set_scrollback(usize::MAX);
        assert_eq!(s.url_at_cell(5).as_deref(), Some("https://a.test/?x=1;y=2"));
    }

    #[test]
    fn sgr_and_x10_mouse_encoding() {
        assert_eq!(
            encode_mouse_sequence(
                MouseProtocolMode::PressRelease,
                MouseProtocolEncoding::Sgr,
                MouseReportKind::Down(0),
                0,
                4,
                9
            ),
            Some(b"\x1b[<0;10;5M".to_vec())
        );
        assert_eq!(
            encode_mouse_sequence(
                MouseProtocolMode::PressRelease,
                MouseProtocolEncoding::Sgr,
                MouseReportKind::Up(0),
                0,
                4,
                9
            ),
            Some(b"\x1b[<0;10;5m".to_vec())
        );
        assert_eq!(
            encode_mouse_sequence(
                MouseProtocolMode::Press,
                MouseProtocolEncoding::Default,
                MouseReportKind::WheelUp,
                0,
                0,
                0
            ),
            Some(vec![0x1b, b'[', b'M', 96, 33, 33])
        );
    }

    #[test]
    fn session_manager_enforces_limit_and_tracks_active_on_close() {
        let mut mgr = SessionManager::new();
        for _ in 0..MAX_SESSIONS {
            assert!(mgr.add_session(24, 80, 500).is_some());
        }
        assert!(mgr.is_full());
        assert!(mgr.add_session(24, 80, 500).is_none());
        mgr.switch_to(2);
        assert_eq!(mgr.active_index(), 2);
        mgr.close_at(1);
        assert_eq!(mgr.active_index(), 1);
        assert_eq!(mgr.len(), MAX_SESSIONS - 1);
    }

    #[test]
    fn only_a_clean_exit_closes_the_tab() {
        let mut s = Session::new(1, 24, 80, 100);
        assert!(!s.finished_cleanly());
        for (code, clean) in [(0, true), (130, true), (1, false), (127, false), (137, false)] {
            s.mark_exited(Some(code));
            assert_eq!(s.finished_cleanly(), clean, "код {code}");
        }
    }

    #[test]
    fn program_name_is_found_behind_the_arch_loader() {
        let name = |args: &[&str]| program(args.join("\0").as_bytes());
        assert_eq!(name(&["-bash"]).as_deref(), Some("bash"));
        assert_eq!(name(&["/usr/bin/vim", "a.txt"]).as_deref(), Some("vim"));
        let ld = "/usr/lib/ld-linux-aarch64.so.1";
        assert_eq!(name(&[ld, "--library-path", "/a:/b", "/usr/bin/htop", "-d"]).as_deref(), Some("htop"));
        assert_eq!(name(&[ld, "--argv0", "/bin/yay", "--library-path", "/a", "/usr/bin/x"]).as_deref(), Some("yay"));
        assert_eq!(name(&[""]), None);
    }
}
