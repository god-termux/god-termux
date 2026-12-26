# Свой вид виджета

`widget new ИМЯ` создаёт три файла в `~/.config/god-termux/widgets/ИМЯ`. Любой можно удалить, тогда эта часть останется обычной.
Правки видны сразу после сохранения.

- `chip.html`: содержимое значка, высота полоски 26 пикселей;
- `card.html`: содержимое карточки, она прокручивается сама;
- `style.css`: стили. Начинайте каждое правило с `.w-ИМЯ`, иначе оно изменит и чужие виджеты.

Папка `mem`, `cpu`, `net` или `clock` так же заменяет вид встроенного виджета.

## Пример

```html
<!-- card.html -->
<div class="title">Сервер</div>
<p class="state" data-class-bad="errors > 0">Ошибок: {{errors}}</p>
<div class="row" data-for="r in rows"><span class="name">{{r.name}}</span><span>{{r.value}}</span></div>
<div class="buttons">
  <button data-on-click="run('htop')">Открыть htop</button>
  <button data-on-click="sh('widget set server --errors 0')">Сбросить</button>
</div>
```

```css
/* style.css */
.w-server .state { color: var(--sub); }
.w-server .state.bad { color: #e5484d; font-weight: bold; }
```

```sh
widget set server --text работает --errors 2 --rows "Порт=8080"
```

## Данные

- `{{ключ}}` вставляет любое значение из `widget set`, ключи можно придумывать свои.
- `data-if="условие"` показывает элемент, `data-class-ИМЯ="условие"` добавляет класс.
- `data-for="r in rows"` повторяет элемент. Списками приходят `rows` (`r.name`, `r.value`), `buttons` (`b.name`, `b.run`) и `history` (высота в процентах).
- В условиях есть сравнения, `&&`, `||`, `!` и скобки. Арифметики нет, считайте в своей программе.
- Готовые признаки: `has_rows`, `has_buttons`, `has_history`, `has_progress`, `open` (карточка раскрыта).

## Функции для `data-on-click`

| Функция | Что делает |
|---|---|
| `run('команда')` | выполняет в новой вкладке |
| `sh('команда')` | выполняет в фоне, в оболочке Termux |
| `open('имя')`, `shut()` | раскрывает другую карточку, закрывает |
| `copy('текст')`, `toast('текст')` | копирует, показывает сообщение |

## Что умеет разметка

Рисует библиотека rakit, это не браузер: JavaScript, SVG, видео и цветных смайлов нет.

- Теги: `div`, `span`, `p`, `h1`–`h6`, `b`, `strong`, `i`, `em`, `ul`, `ol`, `li`, `button`, `img` (только PNG), `br`, `hr`, `pre`, `section` и похожие.
- HTML разбирается строго: закрывайте каждый тег. При ошибке в карточке или значке появится её текст, остальные виджеты продолжат работать.
- CSS: flex, grid, `position`, отступы, рамки, скругления, тени, градиенты, `transform`, `transition`, `@keyframes`, `var()`, `calc()`.
- Цвета темы: `var(--text)`, `var(--sub)`, `var(--line)`, `var(--card)`, `var(--bar)`, `var(--accent)`. Они сами меняются вместе с темой.
- Готовые классы: `title`, `label`, `text`, `rows`, `row`, `name`, `number`, `buttons`, `line` с `fill` внутри.
- Поля ввода не работают: клавиатура в карточках не открывается.
- Бесконечная анимация заставляет телефон рисовать без остановки, не используйте её в значке.
