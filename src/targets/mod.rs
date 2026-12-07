//! Multiple target computers behind one controller.
//!
//! See [`crate::config::TargetsConfig`] for the data model. Only one target is
//! live at a time.

pub mod plan;
pub mod resolve;

pub use plan::{ensure_seeded, new_target_id, validate_target, Activation, TargetChanges};
pub use resolve::DeviceRoots;
