//! HTTP utilities shared by the framework and Business Modules.
//!
//! See `docs/design.md`, section 7.

pub mod extract;

pub use extract::{Json, Path, Query};
