//! State files: `KvStateFile`, a
//! persistent key-value store with atomic, synchronized saves.

pub mod kv_state_file;
pub mod kv_state_file_backend;

pub use kv_state_file::{
    IKvStateFileBackend, KvStateClock, KvStateEntry, KvStateFile, KvStateFileAccess,
    KvStateFileSync, TimePoint,
};
pub use kv_state_file_backend::make_kv_state_file_backend;
