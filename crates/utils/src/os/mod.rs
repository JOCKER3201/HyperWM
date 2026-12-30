//! Operating system wrappers: files, descriptors, process locks, child processes
//! and named semaphores.

pub mod file;
pub mod file_descriptor;
pub mod proc_lock;
pub mod process;
pub mod semaphore;

pub use file_descriptor::FileDescriptor;
pub use proc_lock::{ProcLock, ProcLockData, ProcLockFlags, ProcLockObtainingError};
pub use process::Process;
pub use semaphore::Semaphore;
