//! The smart pointers `Sp`/`Wp`/`Up` (shared, weak and unique),
//! `Asp`/`Awp` (atomic) and casts, plus the HyperWM idioms built on them:
//! `Pinned`, `Mut<T>` and `Global<T>`. The rules for using them are in
//! docs/CONVENTIONS.md.

pub mod atomic;
pub mod casts;
pub mod global;
pub mod impl_base;
pub mod mut_cell;
pub mod pinned;
pub mod shared_ptr;
pub mod unique_ptr;
pub mod weak_ptr;

pub use atomic::{Asp, Awp, make_atomic_shared};
pub use casts::{Castable, DynamicPointerCast, dynamic_pointer_cast, reinterpret_pointer_cast};
pub use global::Global;
pub use impl_base::Object;
pub use mut_cell::{Mut, erase_if};
pub use pinned::Pinned;
pub use shared_ptr::{Sp, make_shared, make_shared_cyclic};
pub use unique_ptr::{Up, make_unique, make_unique_cyclic};
pub use weak_ptr::Wp;
