//! Design prototype A for HyperWM.
//!
//! Shows the idioms HyperWM's pointer model, signals and resource dispatch
//! are built from:
//! * `memory`: `Sp`/`Wp`/`Up` over one control block, `Pinned` guards,
//!   `Object::destructor`, `dynamic_pointer_cast`, `upcast!`;
//! * `mutcell`: `Mut<T>`, the interior-mutability convention;
//! * `signal`: `SignalT` with snapshot-based emission semantics;
//! * `global`: globals holding a unique pointer;
//! * `wl`: a sketch of the Wayland server core and of generated wrappers.

pub mod atomic;
pub mod global;
pub mod memory;
pub mod mutcell;
pub mod signal;
pub mod wl;

pub use memory::{
    Castable, DynamicPointerCast, Object, Pinned, Sp, Up, Wp, dynamic_pointer_cast, make_shared,
    make_shared_cyclic, make_unique, make_unique_cyclic, reinterpret_pointer_cast,
};
pub use mutcell::Mut;
pub use signal::{ListenerHandle, SignalT};

/// Removes the elements matching `pred` from a plain local vector and returns the count.
/// For `Mut<Vec<T>>` members use `Mut::erase_if`, which drops after the
/// borrow ends.
pub fn erase_if<T>(vec: &mut Vec<T>, mut pred: impl FnMut(&T) -> bool) -> usize {
    let before = vec.len();
    vec.retain(|item| !pred(item));
    before - vec.len()
}
