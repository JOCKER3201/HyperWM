// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The hook callback is an `Rc<dyn Fn()>` (docs/CONVENTIONS.md section 4); an
// empty callback cannot be expressed, so `add_post_dispatch` has no
// empty-callback check.

use std::rc::Rc;

use crate::impl_castable;
use crate::memory::{Castable, Object};

pub trait IPostDispatchHook: Castable {}

pub struct PostDispatchHook {
    callback: Rc<dyn Fn()>,
}

impl PostDispatchHook {
    pub fn new(callback: Rc<dyn Fn()>) -> Self {
        Self { callback }
    }

    pub fn call(&self) {
        (self.callback)();
    }
}

impl IPostDispatchHook for PostDispatchHook {}
impl Object for PostDispatchHook {}
impl_castable!(PostDispatchHook: dyn IPostDispatchHook);
