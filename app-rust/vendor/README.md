# Свои копии библиотек

Исходники лежат в репозитории и правятся прямо здесь. Сборка не скачивает и не патчит их.

| Каталог | Откуда | Что изменено |
|---|---|---|
| `gpui-mobile/` | [itsbalamurali/gpui-mobile](https://github.com/itsbalamurali/gpui-mobile), коммит `391d8b5bf9803020cf6eba09c5d0758d21fd17f5`; взяты `src/`, `Cargo.toml`, README и лицензии | замеры для профайлера (`PROBE`), публичные реэкспорты; восстановление после потери видеокарты и повтор непоказанного кадра (`android/window.rs`); новое окно в том же процессе (`begin_activity` и `Slot` в `android/jni.rs`, `release` в `platform.rs` и `window.rs`, `close` в `dispatcher.rs`); шрифты через mmap (`system_fonts` в `platform.rs`), возврат памяти при сворачивании (`trim_heap`), видеокарта отпускается через 10 с в фоне (`release_gpu` в `window.rs`); клавиатуру обслуживает само приложение (`set_keyboard_handler`), поле для чтения с экрана ищет Rust (`host_view` в `android/a11y.rs`), поэтому `GpuiInputActivity` не нужен |
| `gpui-pre-wgpu/` | crates.io, `gpui-pre-wgpu` 0.3.12 | производительность на Mali-G57: `shaders.wgsl`, `wgpu_renderer.rs`, `retained.rs` и связанные файлы; кадры программ прямо из буферов видеокарты: `external.rs`; прозрачность подчёркиваний и рамок без фона в `shaders.wgsl`; сравнение быстрых путей с простым: `check.rs`; блоки видеопамяти по 4 МБ (`memory_hints` в `wgpu_context.rs`) и её освобождение при сворачивании; `release_gpu` закрывает видеокарту целиком, `recover` открывает |

Обе библиотеки распространяются по Apache-2.0 (текст лицензии лежит в каждом каталоге). При обновлении перенесите правки
поверх новой версии; отличия от нынешней основы видны по истории Git и по удалённым `*.patch` в ней.

Тесты рендера (рисуют на видеокарте телефона, окна не открывают):

```sh
cargo test --release --offline --locked -p gpui-pre-wgpu --lib -- --test-threads=1
```

Строка `lose=N` в `~/.termux/gpui-gfx.conf` один раз отключает видеокарту на кадре N: так проверяется восстановление.
