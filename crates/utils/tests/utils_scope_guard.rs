// HyperWM tests of `ScopeGuard`.

use std::cell::Cell;
use std::rc::Rc;

use hyperwm_utils::utils::ScopeGuard;

#[test]
fn utils_scope_guard() {
    let ran = Rc::new(Cell::new(0));
    {
        let r = ran.clone();
        let _x = ScopeGuard::new(move || r.set(r.get() + 1));
        assert_eq!(ran.get(), 0);
    }
    assert_eq!(ran.get(), 1);
}
