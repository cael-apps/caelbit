//! CaelBit's application logic, kept apart from the window so it can be tested on its own.
//!
//! * [`state`] – what the app remembers (attached program, scan, table, pointer results, extensions)
//! * [`api`] – every operation the window can ask for
//! * [`background`] – the ticker (freezing, extension ticks) and the hotkey watcher

pub mod api;
pub mod background;
pub mod state;

pub use state::AppState;
