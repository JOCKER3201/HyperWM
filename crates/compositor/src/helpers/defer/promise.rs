// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The stored `then` callback is a `Mut<Option<Rc<dyn Fn>>>` (docs/CONVENTIONS.md, section 4); `make` takes the passed-but-not-stored function as `impl FnOnce`.
// `PromiseResult::result` clones the value.

use std::rc::Rc;

use hyperwm_utils::memory::{Mut, Object, Sp, make_shared};

/// The `then` callback of a promise.
type ThenFn<T> = Rc<dyn Fn(Sp<PromiseResult<T>>)>;

/// The resolving side of a promise.
pub struct PromiseResolver<T: 'static> {
    promise: Sp<Promise<T>>,
}

impl<T: 'static> Object for PromiseResolver<T> {}

impl<T: 'static> PromiseResolver<T> {
    fn new(promise: Sp<Promise<T>>) -> Self {
        Self { promise }
    }

    /// `resolve`.
    pub fn resolve(&self, value: T) {
        if self.promise.result.get().valid() {
            return;
        }

        self.promise.result.set(PromiseResult::result_of(value));

        let Some(then) = self.promise.then.get() else {
            return;
        };

        then(self.promise.result.get());
    }

    /// `reject`.
    pub fn reject(&self, reason: &str) {
        if self.promise.result.get().valid() {
            return;
        }

        self.promise
            .result
            .set(PromiseResult::err(reason.to_string()));

        let Some(then) = self.promise.then.get() else {
            return;
        };

        then(self.promise.result.get());
    }
}

/// The outcome of a promise: a value or an error.
pub struct PromiseResult<T: 'static> {
    result: Option<T>,
    error: String,
    has_error: bool,
}

impl<T: 'static> Object for PromiseResult<T> {}

impl<T: 'static> PromiseResult<T> {
    /// Returns whether it has error.
    pub fn has_error(&self) -> bool {
        self.has_error
    }

    /// `result`: the value, `T{}` for a rejected promise.
    pub fn result(&self) -> T
    where
        T: Clone + Default,
    {
        self.result.clone().unwrap_or_default()
    }

    /// `error`.
    pub fn error(&self) -> String {
        self.error.clone()
    }

    fn result_of(result: T) -> Sp<PromiseResult<T>> {
        make_shared(PromiseResult {
            result: Some(result),
            error: String::new(),
            has_error: false,
        })
    }

    fn err(reason: String) -> Sp<PromiseResult<T>> {
        make_shared(PromiseResult {
            result: None,
            error: reason,
            has_error: true,
        })
    }
}

/// A value that arrives later.
pub struct Promise<T: 'static> {
    then: Mut<Option<ThenFn<T>>>,
    result: Mut<Sp<PromiseResult<T>>>,
}

impl<T: 'static> Object for Promise<T> {}

impl<T: 'static> Promise<T> {
    fn new() -> Self {
        Self {
            then: Mut::new(None),
            result: Mut::new(Sp::null()),
        }
    }

    /// `make`.
    pub fn make(fn_: impl FnOnce(Sp<PromiseResolver<T>>)) -> Sp<Promise<T>> {
        let sp = make_shared(Promise::<T>::new());
        fn_(make_shared(PromiseResolver::new(sp.clone())));
        sp
    }

    /// `then`.
    pub fn then(&self, fn_: impl Fn(Sp<PromiseResult<T>>) + 'static) {
        let then: ThenFn<T> = Rc::new(fn_);
        self.then.set(Some(then.clone()));
        let result = self.result.get();
        if result.valid() {
            then(result);
        }
    }
}
