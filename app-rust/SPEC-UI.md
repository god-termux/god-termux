# Спецификация интерфейса god-termux для переноса на GPUI

Снято с кода форка (`app/src/main/res`, `TermuxActivity`, `TermuxTerminalViewClient`) 2026-12-16.
Переносим один в один; расхождения оговариваем явно. dp = логический пиксель GPUI.

## Палитра (`termux-shared/src/main/res/values{,-night}/god_colors.xml`)
Тёмная тема (основная), `#AARRGGBB`:
| имя | тёмная | светлая |
|---|---|---|
| god_accent | #7AA7FF | #2F6BFF |
| god_on_accent | #0B1220 | #FFFFFF |
| god_bg | #0E0F12 | #F3F4F7 |
| god_surface | #1A1C21 | #FFFFFF |
| god_surface2 | #23262D | #ECEEF3 |
| god_outline | #2C2F36 | #E3E5EA |
| god_text | #EDEEF0 | #16181D |
| god_text2 | #9AA0AA | #646B76 |
| god_accent_soft | #337AA7FF | #1F2F6BFF |
| god_glass | #E61A1C21 | #E6FFFFFF |
| god_glass2 | #9923262D | #99ECEEF3 |
| god_glass_line | #33FFFFFF | #33FFFFFF |
| god_handle | #2A1A1C21 | #26FFFFFF |
| god_handle_line | #1AFFFFFF | #1AFFFFFF |

## Корень (`activity_termux.xml`)
- Вертикальный: основная область (вес 1, горизонтальные поля 3dp) + пустая полоска 1dp снизу; `fitsSystemWindows`.
- В основной области: `DrawerLayout` сверху до `toolbar_nav`; ручка шторки; страницы тулбара внизу.
- Терминал на весь `DrawerLayout`; полоса прокрутки справа: ширина 4dp, цвет #66FFFFFF.

## Шторка (левая, `left_drawer`)
- Ширина 288dp, высота по родителю, отступ 8dp со всех сторон, `gravity=start`.
- Фон: заливка god_glass, обводка 1dp god_glass_line, скругление 28dp.
- Шапка: отступы слева 22, справа 14, сверху 26, снизу 10dp; заголовок «god-termux» 22sp жирный god_text (вес 1);
  кнопка настроек 48x48dp, padding 10dp, фон круг god_surface2, иконка `ic_settings`.
- Список сеансов: вес 1, padding сверху 4 и снизу 8dp. Строка: minHeight 60dp, padding слева 26, справа 20,
  сверху и снизу 10dp, текст 15sp. Выбранный сеанс: фон god_accent_soft, обводка 1dp god_accent,
  скругление 16dp, внешние отступы 10dp по бокам и 3dp сверху/снизу, padding внутри 22/12/16/12.
- Низ: padding 14/6/14/18dp; две кнопки по 56dp высотой, равной ширины, зазор 12dp (6+6):
  «Keyboard» (tonal: фон god_glass2, текст god_accent, скругление 14dp) и «New session» (filled: god_accent, текст god_on_accent, 14dp).
- Долгое нажатие на строку сеанса: меню (переименовать, закрыть) — сверить с `TermuxSessionsListViewController`.

## Ручка шторки
18x96dp, прижата к левому краю по центру по вертикали; фон god_handle, обводка 1dp god_handle_line,
скругление правых углов 12dp; иконка `god_ic_chevron` (padding 2dp). Всегда видна (краевой свайп часто съедает система).

## Тулбар
- `terminal_toolbar_view_pager`: высота 37.5dp, фон чёрный, внизу. Страницы: макросы | extra keys | текстовый ввод (`ViewPager`).
- `toolbar_nav` над ним: высота 34dp, padding 2dp сверху/снизу; кнопки-стрелки 76dp шириной (фон god_glass2, скругление 12dp, icon padding 5dp),
  между ними подпись страницы 12sp god_text2. Видимость переключается кодом (в разметке `gone`).
- Extra keys по умолчанию: `[['ESC','/',{key: '-', popup: '|'},'HOME','UP','END','PGUP'], ['TAB','CTRL','ALT','LEFT','DOWN','RIGHT','PGDN']]`
  из `~/.termux/termux.properties` (`extra-keys`, `extra-keys-style`, `extra-keys-text-all-caps`). Кнопка: god_surface2, god_text, скругление 14dp.
- Макросы: `com.termux.mod.macros` (`MacroPanel` 278 строк, `RadialMenu`/`RadialGesture`) — отдельный этап, читать код при переносе.

## Жесты терминала (`TermuxTerminalViewClient`)
- Одиночный тап: если включено открытие ссылок по тапу и под пальцем слово-ссылка, открыть её; иначе (без мыши и без mouse tracking) показать клавиатуру.
- Щипок: порог 0,9..1,1; вне порога меняет размер шрифта на шаг и сбрасывает масштаб в 1,0.
- Долгое нажатие: `onLongPress` возвращает false, дальше выделение текста Termux (слово, ползунки) и контекстное меню.
- Кнопка «Keyboard» в шторке: `onToggleSoftKeyboardRequest` (режим «отключать/включать» или «показать/скрыть» по настройке).

## Контекстное меню (`TermuxActivity`, порядок)
Select URL, Share transcript, Share selected text (только при выделении), Autofill username/password (если доступно),
Reset, Kill process (%d, активен только пока процесс жив), Style, Keep screen on (галка), Help, Settings, Report Issue.

## Не снято, читать при переносе соответствующего этапа
`TermuxSessionsListViewController`, `TermuxTerminalSessionActivityClient` (переключение, заголовки, уведомления),
`ExtraKeysView`/`ExtraKeysInfo` (termux-shared), `MacroPanel`, `activity_settings.xml` и настройки, иконки `ic_*.xml`,
`TermuxService` (уведомление, wake lock), шрифт и цвета из `~/.termux/{font.ttf,colors.properties}`.
