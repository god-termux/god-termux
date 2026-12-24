//! Интерфейс на HTML и CSS для God Terminal.
//!
//! Переписанный на Rust `rakit_ui` из foxy-engine (изменённая копия
//! <https://github.com/rakithq/rakit-ui>, лицензия zlib). Это изменённая версия,
//! а не исходная библиотека: см. `LICENSE` и `README.md`.
pub mod anim;
pub mod bind;
pub mod cascade;
pub mod css;
pub mod diag;
pub mod dom;
pub mod easing;
pub mod expr;
#[cfg(feature = "fonts")]
pub mod fonts;
pub mod form;
pub mod html;
pub mod inline;
pub mod layout;
pub mod input;
pub mod paint;
pub mod nav;
#[cfg(feature = "raster")]
mod cover;
#[cfg(feature = "raster")]
pub mod raster;
pub mod show;
#[cfg(feature = "raster")]
pub mod tiles;
pub mod style;
pub mod text;
pub mod token;
pub mod ui;
pub mod value;

pub use diag::{Diagnostic, Severity};
pub use dom::ElementId;
pub use expr::Value;
pub use input::Key;
pub use nav::Dir;
pub use ui::{Action, DocId, Event, EventKind, Ui};
