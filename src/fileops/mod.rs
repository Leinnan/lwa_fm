//! File operations run in `dirfleet_effects::fileops`; the types are in
//! `dirfleet_core::fileops`.

pub mod trash_bin;

#[cfg(test)]
pub use dirfleet_effects::fileops::{FileOp, Origin};
pub use dirfleet_effects::fileops::{Outcome, Undo, display_name, validate_name};
