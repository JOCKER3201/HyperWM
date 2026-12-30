// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The guard holds an `Option<Box<dyn FnOnce()>>`, run in `Drop` at most once
// (docs/CONVENTIONS.md section 9).

/// Calls a function when it goes out of scope.
pub struct ScopeGuard {
    func: Option<Box<dyn FnOnce()>>,
}

impl ScopeGuard {
    pub fn new(func: impl FnOnce() + 'static) -> Self {
        Self {
            func: Some(Box::new(func)),
        }
    }
}

impl Drop for ScopeGuard {
    fn drop(&mut self) {
        if let Some(func) = self.func.take() {
            func();
        }
    }
}
