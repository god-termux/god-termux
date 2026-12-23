# rakit

Интерфейс на HTML и CSS для God Terminal. Это изменённая версия Rakit UI, целиком переписанная на Rust.
За основу взят `modules/rakit_ui` из `envefox/foxy-engine` (ветка `dev`, коммит `189f5ce2`), сама она
происходит от [rakithq/rakit-ui](https://github.com/rakithq/rakit-ui) (коммит `c0e60155`). Лицензия zlib, текст в [LICENSE](LICENSE).
Это не исходная библиотека, и авторы Rakit UI за неё не отвечают.

## Как подключить

```rust
use rakit::{fonts::FileFonts, ui::Ui};

let mut ui = Ui::new(Box::new(FileFonts::new().with_system()));
ui.set_viewport(393.0, 780.0, 2.75);
ui.set("app", "sessions", 2.0);
let page = ui.load("/путь/index.html");
ui.update(0.016);                       // время кадра в секундах
for action in ui.take_actions() { /* вызовы из data-on-click */ }
```

`Ui::paint` отдаёт список рисунков, `Ui::compose` (возможность `raster`) раскладывает его на прямоугольники и плитки
для видеокарты, `Ui::snapshot` рисует кадр на процессоре. После простоя ограничивайте время кадра сами.

В God Terminal всё это делает `src/rakit_page.rs`. Своя страница лежит в `~/.config/god-termux/rakit/index.html`.
Ей доступны модель `app` (`sessions`, `font_size`, `dark`) и функции `run(команда)`, `copy(текст)`, `toast(текст)`,
`settings()` и `close()`.

## Проверка

```sh
cargo test --features raster
```

| Тест | С чем сверяется |
|---|---|
| `browser.rs` | рамки элементов и строк с записями Chrome |
| `values.rs` | переходы, порядок фокуса и селекторы с записями Chrome |
| `images.rs` | рисунок со снимками Chrome, плитки с прямым рисованием |
| `behaviour.rs` | ввод, привязки, события |
| `demo.rs` | встроенная страница God Terminal |

Записи и снимки взяты из тестов Rakit UI. Двенадцать страниц из `NEWER` в `browser.rs` проверяют то, чего в версии foxy-engine
ещё нет, и могут не сходиться. Шрифты в `tests/browser/fonts` распространяются по OFL 1.1.

## Отличия от исходной библиотеки

- вместо C API интерфейс Rust, вместо HarfBuzz и FreeType крейты harfrust и skrifa;
- flex, grid, block и float считает taffy;
- рисованием занимается приложение, готовых шейдеров нет;
- из картинок читаются только PNG.

## Замеры

Кадр ядра: `cargo test --release --features raster --test speed -- --ignored --nocapture --test-threads 1`.

Окно целиком, из `app-rust`: `cargo test --release --lib -- --ignored --nocapture measure_long` (ещё `measure_demo` и `measure_leak`). В Termux по умолчанию рисует программный Vulkan. Чтобы мерить на Mali, нужна папка со ссылками `libvulkan.so` и `libvulkan.so.1` на `/system/lib64/libvulkan.so` в `LD_LIBRARY_PATH`.
