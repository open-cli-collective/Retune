//! File-backed Last.fm importer. All disk operations are synchronous.
mod store;
pub use store::*;
pub mod checkpoint;
pub mod cluster_store;
pub mod model;
pub mod summary;
use crate::lastfm::review::{LASTFM_MAPPINGS_VERSION, SESSION_VERSION};
pub const MAX_SERIALIZED_SESSION_BYTES: usize = 512 * 1024 * 1024;
pub const MAX_RAW_CACHE_BYTES: u64 = 100 * 1024 * 1024;
pub const LASTFM_SYNC_VERSION: u8 = 1;
