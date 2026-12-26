# Your own widget look

`widget new NAME` makes three files in `~/.config/god-termux/widgets/NAME`. You may delete any of them, that part then keeps the usual
look. Changes show up as soon as you save.

- `chip.html`: the item in the strip, which is 26 pixels high;
- `card.html`: the inside of the card, it scrolls by itself;
- `style.css`: styles. Start every rule with `.w-NAME`, or it changes other widgets too.

A folder called `mem`, `cpu`, `net` or `clock` replaces the look of a built-in widget in the same way.

## Example

```html
<!-- card.html -->
<div class="title">Server</div>
<p class="state" data-class-bad="errors > 0">Errors: {{errors}}</p>
<div class="row" data-for="r in rows"><span class="name">{{r.name}}</span><span>{{r.value}}</span></div>
<div class="buttons">
  <button data-on-click="run('htop')">Open htop</button>
  <button data-on-click="sh('widget set server --errors 0')">Reset</button>
</div>
```

```css
/* style.css */
.w-server .state { color: var(--sub); }
.w-server .state.bad { color: #e5484d; font-weight: bold; }
```

```sh
widget set server --text running --errors 2 --rows "Port=8080"
```

## Data

- `{{key}}` inserts any value from `widget set`, you may invent your own keys.
- `data-if="condition"` shows an element, `data-class-NAME="condition"` adds a class.
- `data-for="r in rows"` repeats an element. Lists are `rows` (`r.name`, `r.value`), `buttons` (`b.name`, `b.run`) and `history` (height in percent).
- Conditions have comparisons, `&&`, `||`, `!` and brackets. There is no arithmetic, calculate in your program.
- Ready flags: `has_rows`, `has_buttons`, `has_history`, `has_progress`, `open` (the card is open).

## Functions for `data-on-click`

| Function | What it does |
|---|---|
| `run('command')` | runs in a new tab |
| `sh('command')` | runs in the background, in the Termux shell |
| `open('name')`, `shut()` | opens another card, closes it |
| `copy('text')`, `toast('text')` | copies, shows a message |

## What the markup supports

It is drawn by the rakit library, not by a browser: there is no JavaScript, SVG, video or colour emoji.

- Tags: `div`, `span`, `p`, `h1`–`h6`, `b`, `strong`, `i`, `em`, `ul`, `ol`, `li`, `button`, `img` (PNG only), `br`, `hr`, `pre`, `section` and similar.
- HTML is parsed strictly: close every tag. On an error its text appears in the card or the strip, other widgets keep working.
- CSS: flex, grid, `position`, margins, borders, rounded corners, shadows, gradients, `transform`, `transition`, `@keyframes`, `var()`, `calc()`.
- Theme colours: `var(--text)`, `var(--sub)`, `var(--line)`, `var(--card)`, `var(--bar)`, `var(--accent)`. They follow the theme.
- Ready classes: `title`, `label`, `text`, `rows`, `row`, `name`, `number`, `buttons`, `line` with `fill` inside.
- Input fields do not work: the keyboard does not open in cards.
- An endless animation makes the phone draw all the time, do not use one in the strip.
