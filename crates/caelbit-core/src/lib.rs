//! CaelBit core: everything the memory editor does that isn't the window.
//!
//! * [`process`]  – listing programs, attaching, reading/writing memory (Windows, plus Linux for tests)
//! * [`value`]    – value types and text <-> bytes conversion
//! * [`multiplier`] – numbers a game keeps as a fixed multiple of the one it shows
//! * [`scan`]     – first/next value scans
//! * [`pattern`]  – byte patterns ("48 8B 05 ?? ?? ?? ??")
//! * [`address`]  – address expressions, pointer chains, pattern-based addresses
//! * [`table`]    – the table file format (TOML)
//! * [`pack`]     – one-file tables: a table, its extensions and its notes in one zip file
//! * [`pointer`]  – pointer scanner
//! * [`ct`]       – Cheat Engine .CT import
//! * [`script`]   – sandboxed Rhai extensions
//! * [`hotkey`]   – key combinations and global key polling
//! * [`engine`]   – recognising the game engine (Unity), and where Mono keeps its names
//! * [`fake`]     – an in-memory fake process used by tests

pub mod address;
pub mod ct;
pub mod engine;
pub mod fake;
pub mod hotkey;
pub mod multiplier;
pub mod pack;
pub mod pattern;
pub mod pointer;
pub mod process;
pub mod readme;
pub mod scan;
pub mod script;
pub mod table;
pub mod util;
pub mod value;
