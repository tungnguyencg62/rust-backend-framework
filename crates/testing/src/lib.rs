//! Test helpers for applications built on the framework.
//!
//! - [`MemoryStorage`]: in-memory [`Storage`](fw_storage::Storage).
//!
//! Planned (see `docs/design.md`, section 12): fake JWT generation,
//! `Principal` builders with arbitrary permissions.

mod storage;

pub use storage::MemoryStorage;
