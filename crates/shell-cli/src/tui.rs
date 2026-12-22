pub mod complete;
pub mod editor;
pub mod highlight;
mod keys;

pub use editor::{LineEditor, ReadLineResult};

#[cfg(test)]
#[path = "../tests/unit/tui.rs"]
#[expect(
    clippy::disallowed_methods,
    reason = "test fixtures are built in private temp dirs and helper programs are spawned directly"
)]
mod tests;
