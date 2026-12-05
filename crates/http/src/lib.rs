//! HTTP utilities shared by the framework and Business Modules.
//!
//! See `docs/design.md`, section 7.

pub mod extract;
pub mod validate;

pub use extract::{Json, Path, Query};
pub use validate::{ValidatedJson, ValidatedQuery};

/// Re-exported for `#[validate(...)]` helpers; the derive itself needs a
/// direct `validator` dependency (see [`validate`]).
pub use validator;
