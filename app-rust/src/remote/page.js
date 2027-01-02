'use strict';
// Страница терминала. Экран приходит готовыми строками, отсюда уходят нажатия и команды.
const $ = id => document.getElementById(id);
const term = $('term'), box = $('screen'), cursor = $('cursor'), hint = $('hint'), input = $('input');
const touch = matchMedia('(pointer: coarse)').matches;
let english = !/^(ru|uk|be|kk)/.test(navigator.language);
const tr = (ru, en) => english ? en : ru;

// ---- память браузера ----
const memory = {
  get: (name, other) => { try { return localStorage.getItem(name) ?? other; } catch { return other; } },
  set: (name, value) => { try { value === null ? localStorage.removeItem(name) : localStorage.setItem(name, value); } catch {} },
};
let key = memory.get('key', '');
if (location.hash.length > 1) {
  key = decodeURIComponent(location.hash.slice(1));
  memory.set('key', key);
  // Ключ не должен остаться в адресной строке и истории.
  history.replaceState(null, '', location.pathname);
}
let fontSize = Number(memory.get('font', 14)) || 14;
let keysOpen = memory.get('keys', touch ? '1' : '') === '1';

// ---- связь ----
let view = 0, tab = 0, tabs = [], look = {keys: [], macros: []};
const auth = () => ({Authorization: 'Bearer ' + key});
const pause = ms => new Promise(done => setTimeout(done, ms));

async function listen() {
  for (let wait = 500; ; wait = Math.min(wait * 2, 5000)) {
    try {
      if (!key) await askKey();
      const answer = await fetch('api/stream' + (tab ? '?tab=' + tab : ''), {headers: auth()});
      if (answer.status === 401) {
        key = '';
        memory.set('key', null);
        await askKey(true);
        wait = 250;
        continue;
      }
      if (!answer.ok) throw new Error(answer.status);
      wait = 250;
      const reader = answer.body.pipeThrough(new TextDecoderStream()).getReader();
      for (let rest = ''; ;) {
        const {value, done} = await reader.read();
        if (done) break;
        const lines = (rest + value).split('\n');
        rest = lines.pop();
        for (const line of lines) if (line) take(JSON.parse(line));
      }
    } catch (e) {
      console.warn(e);
    }
    view = 0;
    term.classList.add('away');
    say(tr('Нет связи с телефоном, подключаюсь…', 'No connection to the phone, reconnecting…'), 0);
    await pause(wait);
  }
}

async function call(all) {
  const answer = await fetch('api/do', {method: 'POST', headers: auth(), body: JSON.stringify({view, all})});
  if (!answer.ok) throw new Error(answer.status);
  const result = await answer.json();
  if (result.error && result.error !== 'view') say(result.error);
  return result;
}

// Нажатия уходят по порядку: следующие ждут, пока дойдут прежние.
let queue = [], busy = false;
async function send(op) {
  if (!view) return;
  const last = queue.at(-1);
  if (op.do === 'text' && last?.do === 'text') last.text += op.text;
  else if (op.do === 'wheel' && last?.do === 'wheel') last.lines += op.lines;
  else if (op.do === last?.do && (op.do === 'scroll' || op.do === 'size' || op.what === 'drag' && last.what === 'drag')) Object.assign(last, op);
  else queue.push(op);
  if (busy) return;
  busy = true;
  while (queue.length) {
    try { await call(queue.splice(0)); } catch (e) { say(tr('Нажатие не дошло до телефона', 'The key press did not reach the phone')); }
  }
  busy = false;
}

function take(news) {
  if (news.view) {
    view = news.view;
    queue = [];
    $('note').hidden = true;
    away();
    fit(true);
  }
  if (news.look) dress(news.look);
  if (news.tabs) { tabs = news.tabs; showTabs(); }
  if (news.screen) draw(news.screen);
}

// ---- экран ----
let rows = [], joined = [], lines = [], size = {rows: 0, cols: 0}, state = null, cell = {w: 8, h: 18}, late = null, pressed = null;
const BOLD = 1, ITALIC = 2, UNDERLINE = 4, DIM = 8, WIDE = 16, ALONE = 32;
const color = n => '#' + n.toString(16).padStart(6, '0');

function draw(news) {
  // Пока мышью выделяют текст, строки под ней не меняются.
  if (pressed === 'select') {
    if (late && !news.all && late.tab === news.tab) news.lines = {...late.lines, ...news.lines}, news.all = late.all;
    late = news;
    return;
  }
  if (tab !== news.tab) {
    tab = news.tab;
    showTabs();
    if (!touch && !$('ask').open) input.focus();
  }
  const window_ = !news.rest;
  $('window').hidden = !window_;
  state = news.rest;
  if (window_) {
    $('window').textContent = tr('Это окно программы. Оно видно только на телефоне.', 'This is a program window. It is shown only on the phone.');
    return;
  }
  if (news.all) {
    size = {rows: news.rows, cols: news.cols};
    box.textContent = '';
    rows = Array.from({length: news.rows}, () => box.appendChild(document.createElement('div')));
    joined = [];
    lines = [];
  }
  for (const [i, line] of Object.entries(news.lines)) paint(Number(i), line);
  term.classList.toggle('mouse', state.mouse > 0);
  place();
  const name = tabs.find(t => t.id === tab)?.name;
  document.title = (state.title || name || '') + ' — God Termux';
}

function paint(i, line) {
  const row = rows[i];
  joined[i] = line[0] === 1;
  lines[i] = line;
  row.textContent = '';
  for (const [text, fg, bg, flags] of line.slice(1)) {
    if (fg < 0 && bg < 0 && !flags) { row.append(text); continue; }
    const span = document.createElement('span');
    span.textContent = text;
    if (fg >= 0) span.style.color = color(fg);
    if (bg >= 0) span.style.background = color(bg);
    if (flags & BOLD) span.style.fontWeight = 'bold';
    if (flags & ITALIC) span.style.fontStyle = 'italic';
    if (flags & UNDERLINE) span.style.textDecoration = 'underline';
    if (flags & DIM) span.style.opacity = .6;
    if (flags & WIDE) span.className = 'wide';
    if (flags & ALONE) span.className = 'alone';
    row.append(span);
  }
}

// Знак в клетке: [знак, сколько клеток].
function glyph(row, col) {
  let at = 0;
  for (const [text, , , flags] of (lines[row] ?? []).slice(1)) {
    if (flags & (WIDE | ALONE)) {
      const width = flags & WIDE ? 2 : 1;
      if (col < at + width) return [text, width];
      at += width;
      continue;
    }
    const all = Array.from(text.normalize('NFC'));
    if (col < at + all.length) return [all[col - at], 1];
    at += all.length;
  }
  return [' ', 1];
}

// Терминал мог остаться размером с экран телефона, тогда виден его низ.
const top_ = () => Math.min(2, term.clientHeight - size.rows * cell.h);

function place() {
  const y = top_();
  box.style.top = y + 'px';
  const at = state?.cursor;
  cursor.hidden = hint.hidden = !at;
  if (at) {
    const [text, width] = glyph(...at);
    const left = 4 + at[1] * cell.w, top = y + at[0] * cell.h;
    cursor.className = state.shape;
    cursor.textContent = text;
    Object.assign(cursor.style, {left: left + 'px', top: top + 'px', width: width * cell.w + 'px', height: cell.h + 'px'});
    hint.textContent = state.hint ?? '';
    Object.assign(hint.style, {left: left + 'px', top: top + 'px', maxWidth: (size.cols - at[1]) * cell.w + 'px'});
    Object.assign(input.style, {left: Math.min(left, term.clientWidth - 2) + 'px', top: top + 'px'});
  }
  const all = state ? state.history + size.rows : 1;
  $('bar').hidden = !state?.history;
  $('down').hidden = !state?.offset;
  $('thumb').style.height = Math.max(8, 100 * size.rows / all) + '%';
  $('thumb').style.top = state ? Math.min(92, 100 * (state.history - state.offset) / all) + '%' : 0;
}

function fit(now) {
  term.style.fontSize = fontSize + 'px';
  // Высота строки — как у самого шрифта, тогда рамки из псевдографики не рвутся.
  const probe = document.createElement('span');
  probe.textContent = '0'.repeat(100);
  probe.style.display = 'inline';
  box.append(probe);
  const area = probe.getBoundingClientRect();
  cell = {w: area.width / 100 || 8, h: Math.round(area.height) || 18};
  probe.remove();
  term.style.lineHeight = cell.h + 'px';
  const want = {rows: Math.floor((term.clientHeight - 4) / cell.h), cols: Math.floor((term.clientWidth - 18) / cell.w)};
  if (want.rows > 1 && want.cols > 1 && (now || want.rows !== fit.rows || want.cols !== fit.cols)) {
    Object.assign(fit, want);
    send({do: 'size', ...want});
  }
  place();
}
let fitting = 0;
new ResizeObserver(() => { clearTimeout(fitting); fitting = setTimeout(fit, 80); }).observe(term);

function zoom(by) {
  fontSize = Math.min(40, Math.max(7, fontSize + by));
  memory.set('font', fontSize);
  fit();
}

let fontLoaded = false;
async function dress(news) {
  look = news;
  english = look.english;
  document.documentElement.lang = english ? 'en' : 'ru';
  for (const [name, value] of Object.entries(look.colors)) document.documentElement.style.setProperty('--' + name, value);
  document.documentElement.style.colorScheme = look.dark ? 'dark' : 'light';
  label();
  showKeys();
  if (look.font && !fontLoaded) {
    fontLoaded = true;
    try {
      const face = new FontFace('god', await (await fetch('font', {headers: auth()})).arrayBuffer());
      document.fonts.add(await face.load());
      document.documentElement.style.setProperty('--font', 'god, monospace');
      fit();
    } catch (e) { console.warn(e); }
  }
}

// ---- вкладки ----
function showTabs() {
  const list = $('tabs');
  list.textContent = '';
  for (const t of tabs) {
    const el = document.createElement('div');
    el.className = 'tab';
    el.role = 'tab';
    el.tabIndex = 0;
    el.ariaSelected = String(t.id === tab);
    el.title = [t.name, t.about].filter(Boolean).join(' · ');
    const name = document.createElement('span'), about = document.createElement('small'), shut = document.createElement('button');
    name.append((t.window ? '▣ ' : '') + t.name, about);
    about.textContent = t.about;
    shut.textContent = '×';
    shut.ariaLabel = tr('Закрыть', 'Close') + ' ' + t.name;
    shut.onclick = e => { e.stopPropagation(); closeTab(t); };
    el.append(name, shut);
    el.onclick = () => { send({do: 'open', tab: t.id}); input.focus(); };
    el.onkeydown = e => { if (e.target === el && (e.key === 'Enter' || e.key === ' ')) { e.preventDefault(); e.stopPropagation(); el.click(); } };
    el.ondblclick = () => rename(t);
    el.onauxclick = e => { if (e.button === 1) closeTab(t); };
    list.append(el);
    if (t.id === tab && showTabs.seen !== tab) { showTabs.seen = tab; el.scrollIntoView({block: 'nearest', inline: 'nearest'}); }
  }
}

async function closeTab(t) {
  if (t.busy && await ask(tr('Закрыть «', 'Close “') + t.name + tr('»?', '”?'), tr('В нём работает программа, она остановится.', 'A program is running in it, it will stop.'), null, tr('Закрыть', 'Close')) === null) return;
  send({do: 'close', tab: t.id});
}

async function rename(t) {
  const name = await ask(tr('Имя вкладки', 'Tab name'), '', t.name, tr('Сохранить', 'Save'));
  if (name !== null) send({do: 'rename', tab: t.id, name});
}

// ---- вопросы и меню ----
// Возвращает текст или null, если передумали. Без поля ввода отдаёт пустую строку.
function ask(title, about, text, yes, must) {
  const dialog = $('ask'), field = $('ask-text');
  $('ask-title').textContent = title;
  $('ask-about').textContent = about;
  $('ask-about').hidden = !about;
  field.hidden = text === null;
  field.value = text ?? '';
  $('ask-yes').textContent = yes;
  $('ask-no').textContent = tr('Отмена', 'Cancel');
  $('ask-no').hidden = Boolean(must);
  $('ask-no').onclick = () => dialog.close('no');
  dialog.oncancel = e => { if (must) e.preventDefault(); };
  dialog.returnValue = '';
  if (!dialog.open) dialog.showModal();
  field.select();
  return new Promise(done => {
    dialog.onclose = () => { if (!must) input.focus(); done(dialog.returnValue === 'yes' ? field.value : null); };
  });
}

async function askKey(wrong) {
  while (!key) {
    key = (await ask(tr('Ключ доступа', 'Access key'),
      (wrong ? tr('Этот ключ не подошёл. ', 'This key did not work. ') : '') + tr('Он показан в приложении: Настройки → Терминал в браузере.', 'It is shown in the app: Settings → Terminal in a browser.'),
      '', tr('Войти', 'Sign in'), true) ?? '').trim();
  }
  memory.set('key', key);
}

let noteTimer = 0;
function say(text, ms = 4000) {
  $('note').textContent = text;
  $('note').hidden = false;
  clearTimeout(noteTimer);
  if (ms) noteTimer = setTimeout(() => $('note').hidden = true, ms);
}

function menu(items) {
  const list = $('menu');
  list.textContent = '';
  for (const [text, act] of items) {
    const item = document.createElement('button');
    item.role = 'menuitem';
    item.textContent = text;
    item.onclick = () => { list.hidden = true; input.focus(); act(); };
    list.append(item);
  }
  list.hidden = false;
  list.firstChild.focus();
}
document.addEventListener('pointerdown', e => { if (!$('menu').contains(e.target) && !e.target.closest('.tool')) $('menu').hidden = true; });

$('new').onclick = () => {
  if (!look.arch) return send({do: 'new', kind: ''});
  if (!$('menu').hidden) return $('menu').hidden = true;
  menu([
    [tr('Новый сеанс', 'New session'), () => send({do: 'new', kind: ''})],
    ['Arch Linux', () => send({do: 'new', kind: 'arch'})],
    ['Termux', () => send({do: 'new', kind: 'termux'})],
  ]);
};
$('panel').onclick = () => { keysOpen = !keysOpen; memory.set('keys', keysOpen ? '1' : ''); showKeys(); input.focus(); };
$('more').onclick = () => {
  if (!$('menu').hidden) return $('menu').hidden = true;
  const now = tabs.find(t => t.id === tab);
  menu([
    [tr('Переименовать вкладку', 'Rename the tab'), () => now && rename(now)],
    [tr('Вставить', 'Paste'), pasteButton],
    [tr('Скопировать весь текст', 'Copy all text'), copyAll],
    [tr('Очистить экран', 'Clear the screen'), () => send({do: 'clear'})],
    [tr('Остановить сеанс', 'Stop the session'), () => send({do: 'kill'})],
    [tr('Крупнее', 'Larger text'), () => zoom(1)],
    [tr('Мельче', 'Smaller text'), () => zoom(-1)],
    [tr('На весь экран', 'Full screen'), fullscreen],
    [tr('Забыть ключ', 'Forget the key'), () => { memory.set('key', null); location.reload(); }],
  ]);
};
function label() {
  for (const [id, text] of [['new', tr('Новая вкладка', 'New tab')], ['panel', tr('Клавиши и макросы', 'Keys and macros')], ['more', tr('Меню', 'Menu')], ['down', tr('В конец', 'To the end')], ['input', tr('Ввод в терминал', 'Terminal input')]]) {
    $(id).ariaLabel = text;
    if (id !== 'input') $(id).title = text;
  }
}

async function fullscreen() {
  if (document.fullscreenElement) return document.exitFullscreen();
  await document.documentElement.requestFullscreen();
  // Тогда и Ctrl+W, Ctrl+T, Esc достаются терминалу, а не браузеру.
  navigator.keyboard?.lock?.(['KeyW', 'KeyT', 'KeyN', 'Tab', 'Escape']).catch(() => {});
}

// ---- буфер обмена ----
function selected() {
  const all = getSelection();
  if (!all.rangeCount || all.isCollapsed) return '';
  const range = all.getRangeAt(0);
  let out = '';
  rows.forEach((row, i) => {
    if (!range.intersectsNode(row)) return;
    const part = document.createRange();
    part.selectNodeContents(row);
    if (row.contains(range.startContainer)) part.setStart(range.startContainer, range.startOffset);
    if (row.contains(range.endContainer)) part.setEnd(range.endContainer, range.endOffset);
    // Длинная строка, которую перенёс терминал, остаётся одной.
    out += joined[i] ? part.toString() : part.toString().trimEnd() + '\n';
  });
  return out.replace(/\n$/, '');
}
let copying = null;
document.addEventListener('copy', e => {
  const text = copying ?? selected();
  if (!text) return;
  e.clipboardData.setData('text/plain', text);
  e.preventDefault();
});
// По Wi‑Fi страница открыта без https, там `navigator.clipboard` нет.
function copy(text) {
  copying = text;
  const done = document.execCommand('copy');
  copying = null;
  say(done ? tr('Скопировано', 'Copied') : tr('Браузер не дал скопировать', 'The browser did not allow copying'), 1500);
}
async function copyAll() {
  const {text} = await call([{do: 'copy'}]);
  if (text) copy(text);
}
async function pasteButton() {
  try { paste(await navigator.clipboard.readText()); } catch { say(tr('Браузер не даёт прочитать буфер. Нажмите Ctrl+Shift+V.', 'The browser does not allow reading the clipboard. Press Ctrl+Shift+V.')); }
}
function paste(text) {
  if (text.length > 1e6) return say(tr('Слишком большой текст', 'The text is too long'));
  if (text) send({do: 'paste', text});
}
input.addEventListener('paste', e => { e.preventDefault(); paste(e.clipboardData.getData('text/plain')); });

// ---- клавиатура ----
const NAMES = {
  Enter: 'ENTER', Backspace: 'BKSP', Tab: 'TAB', Escape: 'ESC', ' ': 'SPACE', ArrowUp: 'UP', ArrowDown: 'DOWN', ArrowLeft: 'LEFT', ArrowRight: 'RIGHT',
  Home: 'HOME', End: 'END', PageUp: 'PGUP', PageDown: 'PGDN', Insert: 'INS', Delete: 'DEL',
};
const sticky = {ctrl: false, alt: false, shift: false};
let ctrlDown = false;
const form = e => e.target.closest?.('dialog, #menu, header') && e.target !== input;

document.addEventListener('keyup', e => ctrlDown = e.ctrlKey);
document.addEventListener('keydown', e => {
  ctrlDown = e.ctrlKey;
  if (e.key === 'Escape' && !$('menu').hidden) { $('menu').hidden = true; input.focus(); return e.preventDefault(); }
  if (form(e) || $('ask').open || e.isComposing || e.keyCode === 229 || e.metaKey || e.getModifierState('AltGraph')) return;
  const ctrl = e.ctrlKey, alt = e.altKey, shift = e.shiftKey;
  if (ctrl && !alt && e.code === 'KeyC' && (shift || selected())) {
    if (selected()) { copy(selected()); getSelection().removeAllRanges(); }
    input.focus();
    return e.preventDefault();
  }
  // Вставку браузер сделает сам, в поле ввода.
  if (ctrl && shift && e.code === 'KeyV' || shift && e.key === 'Insert') return input.focus();
  if (shift && !ctrl && (e.key === 'PageUp' || e.key === 'PageDown') && state && !state.full) {
    send({do: 'wheel', lines: (size.rows - 1) * (e.key === 'PageUp' ? 1 : -1), row: 0, col: 0});
    return e.preventDefault();
  }
  const plain = e.key === ' ' && !ctrl && !alt;
  const name = plain ? null : NAMES[e.key] ?? (/^F([1-9]|10|12)$/.test(e.key) ? e.key : null);
  if (name) {
    press(name, {ctrl, alt, shift});
    return e.preventDefault();
  }
  if (ctrl || alt) {
    // Ctrl+С на русской раскладке — та же клавиша, что и Ctrl+C.
    const letter = /^Key([A-Z])$/.exec(e.code)?.[1].toLowerCase();
    const char = e.key.length === 1 && e.key < '\x7f' ? e.key : letter;
    if (!char) return;
    press(char, {ctrl, alt, shift});
    return e.preventDefault();
  }
  // Обычный знак придёт событием input: так работают и мёртвые клавиши, и IME.
  input.focus();
});

function press(name, mods) {
  const all = {ctrl: mods.ctrl || sticky.ctrl, alt: mods.alt || sticky.alt, shift: mods.shift || sticky.shift};
  unstick();
  send({do: 'key', key: name, ...all});
}
function unstick() {
  if (!sticky.ctrl && !sticky.alt && !sticky.shift) return;
  sticky.ctrl = sticky.alt = sticky.shift = false;
  showKeys();
}

// Экранная клавиатура правит уже набранное, поэтому сравниваем поле с тем, что было.
// Невидимый запас впереди нужен, чтобы было что стирать.
const SPARE = '\u200b'.repeat(64);
let before = input.value = SPARE, composing = false;
const refill = () => { if (!composing) before = input.value = SPARE; };
input.addEventListener('compositionstart', () => composing = true);
input.addEventListener('compositionend', () => { composing = false; changed(); });
input.addEventListener('input', changed);
function changed() {
  const now = input.value;
  let same = 0;
  while (same < before.length && before[same] === now[same]) same++;
  const gone = Array.from(before.slice(same)).length, added = now.slice(same).replaceAll('\u200b', '');
  before = now;
  refill();
  if (gone) send({do: 'text', text: '\x7f'.repeat(gone)});
  if (!added) return;
  if ((sticky.ctrl || sticky.alt || sticky.shift) && Array.from(added).length === 1) return press(added, {});
  send({do: 'text', text: added});
}
const away = () => term.classList.toggle('away', !view || document.activeElement !== input || !document.hasFocus());
for (const name of ['focus', 'blur']) { input.addEventListener(name, away); window.addEventListener(name, away); }
window.addEventListener('blur', () => ctrlDown = false);
// Ctrl+W стирает слово в терминале, а браузер закрывает им вкладку.
window.addEventListener('beforeunload', e => { if (ctrlDown && view) e.preventDefault(); });
window.addEventListener('pagehide', () => { if (view) fetch('api/do', {method: 'POST', keepalive: true, headers: auth(), body: JSON.stringify({view, all: [{do: 'bye'}]})}); });

// ---- панель клавиш и макросов ----
function showKeys() {
  const panel = $('keys');
  panel.hidden = !keysOpen;
  $('panel').ariaPressed = String(keysOpen);
  if (!keysOpen) return;
  panel.textContent = '';
  const row = name => { const el = document.createElement('div'); el.className = 'row ' + name; panel.append(el); return el; };
  const add = (to, text, down, on) => {
    const el = document.createElement('button');
    el.textContent = text;
    el.tabIndex = -1;
    if (on !== undefined) el.ariaPressed = String(on);
    down(el);
    to.append(el);
  };
  if (look.macros.length) {
    const list = row('macros');
    look.macros.forEach((m, index) => add(list, m.name, el => {
      el.onpointerdown = e => { if (e.pointerType === 'mouse') e.preventDefault(); };
      el.onclick = () => { send({do: 'macro', index}); if (!touch) input.focus(); };
    }, m.on));
  }
  for (const keys of look.keys) {
    const list = row('');
    for (const k of keys) {
      const mod = {CTRL: 'ctrl', ALT: 'alt', SHIFT: 'shift'}[k.key];
      if (['DRAWER', 'SCROLL', 'FN'].includes(k.key)) continue;
      add(list, k.text, el => {
        let timer = 0;
        const stop = () => clearTimeout(timer);
        el.onpointerdown = e => {
          e.preventDefault();
          if (mod) { sticky[mod] = !sticky[mod]; return showKeys(); }
          tap(k);
          const again = () => { tap(k); timer = setTimeout(again, 60); };
          if (!k.combo && k.key !== 'KEYBOARD' && k.key !== 'PASTE') timer = setTimeout(again, 400);
        };
        el.onpointerup = el.onpointerleave = el.onpointercancel = stop;
      }, mod && sticky[mod]);
    }
  }
}
function tap(k) {
  if (k.key === 'KEYBOARD') return document.activeElement === input ? input.blur() : input.focus();
  if (k.key === 'PASTE') return pasteButton();
  if (k.combo) return send({do: 'combo', keys: k.combo});
  press(k.key, {});
}

// ---- мышь ----
function where(e) {
  const area = term.getBoundingClientRect();
  const limit = (v, most) => Math.max(0, Math.min(most - 1, Math.floor(v)));
  return {row: limit((e.clientY - area.top - top_()) / cell.h, size.rows), col: limit((e.clientX - area.left - 4) / cell.w, size.cols)};
}
const mods = e => ({ctrl: e.ctrlKey, alt: e.altKey, shift: e.shiftKey});
const inside = e => !e.target.closest('#bar, #down, #window');
let spot = '';
term.addEventListener('mousedown', async e => {
  if (!inside(e) || !state) return;
  const at = where(e);
  if (e.button === 0 && (e.ctrlKey || e.metaKey)) {
    e.preventDefault();
    const {url} = await call([{do: 'link', ...at}]);
    if (/^https?:\/\//.test(url)) window.open(url, '_blank', 'noopener,noreferrer');
    return;
  }
  if (state.mouse && !e.shiftKey) {
    e.preventDefault();
    input.focus();
    pressed = e.button;
    spot = at.row + ' ' + at.col;
    return send({do: 'mouse', what: 'down', button: e.button, ...at, ...mods(e)});
  }
  if (e.button === 0) pressed = 'select';
});
window.addEventListener('mousemove', e => {
  if (pressed === 'select' || !state?.mouse || state.mouse < (pressed === null ? 3 : 2) || pressed === null && !e.target.closest?.('#term')) return;
  const at = where(e);
  if (spot === at.row + ' ' + at.col) return;
  spot = at.row + ' ' + at.col;
  send({do: 'mouse', what: pressed === null ? 'move' : 'drag', button: pressed ?? 0, ...at, ...mods(e)});
});
window.addEventListener('mouseup', e => {
  const was = pressed;
  pressed = null;
  if (was === 'select') {
    if (getSelection().isCollapsed) input.focus();
    if (late) { const news = late; late = null; draw(news); }
  } else if (was !== null) {
    send({do: 'mouse', what: 'up', button: was, ...where(e), ...mods(e)});
  }
});
term.addEventListener('contextmenu', e => { if (state?.mouse && !e.shiftKey) e.preventDefault(); });

let wheel = 0;
function roll(pixels, e) {
  wheel += pixels / cell.h;
  const whole = Math.trunc(wheel);
  if (!whole) return;
  wheel -= whole;
  send({do: 'wheel', lines: whole, ...where(e), ...mods(e)});
}
term.addEventListener('wheel', e => {
  e.preventDefault();
  if (e.ctrlKey) return zoom(Math.sign(-e.deltaY));
  roll(-e.deltaY * [1, cell.h, size.rows * cell.h][e.deltaMode], e);
}, {passive: false});

$('down').onclick = () => { send({do: 'scroll', offset: 0}); input.focus(); };
$('bar').addEventListener('pointerdown', e => {
  e.preventDefault();
  const bar = $('bar'), area = bar.getBoundingClientRect();
  const go = e => send({do: 'scroll', offset: Math.round(Math.min(1, Math.max(0, 1 - (e.clientY - area.top) / area.height)) * state.history)});
  bar.setPointerCapture(e.pointerId);
  bar.onpointermove = go;
  bar.onpointerup = bar.onpointercancel = () => bar.onpointermove = null;
  go(e);
});

// ---- палец ----
let finger = null, coast = 0;
term.addEventListener('touchstart', e => {
  cancelAnimationFrame(coast);
  const t = e.touches[0];
  finger = e.touches.length === 1 && inside(e) ? {y: t.clientY, at: e.timeStamp, speed: 0, moved: false} : null;
}, {passive: true});
term.addEventListener('touchmove', e => {
  if (!finger || !getSelection().isCollapsed) return;
  const t = e.touches[0], by = t.clientY - finger.y, ms = Math.max(1, e.timeStamp - finger.at);
  if (!finger.moved && Math.abs(by) < 8) return;
  Object.assign(finger, {y: t.clientY, at: e.timeStamp, speed: finger.speed * .6 + by / ms * .4, moved: true});
  roll(by, {clientX: t.clientX, clientY: t.clientY});
}, {passive: true});
term.addEventListener('touchend', e => {
  const last = finger;
  finger = null;
  if (!last?.moved) return;
  e.preventDefault();
  let {speed} = last, before = performance.now();
  if (e.timeStamp - last.at > 80) return;
  const t = e.changedTouches[0], point = {clientX: t.clientX, clientY: t.clientY};
  const step = now => {
    roll(speed * (now - before), point);
    speed *= Math.exp((before - now) / 320);
    before = now;
    if (Math.abs(speed) > .03) coast = requestAnimationFrame(step);
  };
  coast = requestAnimationFrame(step);
}, {passive: false});

label();
showKeys();
fit();
if (!touch) input.focus();
listen();
