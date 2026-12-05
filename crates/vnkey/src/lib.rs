//! Platform-independent core of UniKey: the Vietnamese composition engine,
//! the 16 Vietnamese character sets, macro (abbreviation) tables, and text
//! conversion between charsets.
//!
//! Nothing in this crate touches the OS; the Windows hook, output injection and
//! clipboard handling live in `unikey-win`.

pub mod charset;
pub mod convert;
pub mod datetime;
pub mod engine;
pub mod macros;
mod tables;

pub use charset::Charset;
pub use convert::{convert, ConvertOptions};
pub use engine::{Edit, Engine, EngineOptions, InputMethod, KeyEvent, MacroQuestion};
pub use macros::{MacroLibrary, MacroTable, Placeholder};
