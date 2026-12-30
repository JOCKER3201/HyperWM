// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The program's `main` is the test `main`; each expectation is an `assert_eq!`.

use hyperwm_backend::misc::attachment::{AttachmentManager, IAttachment};
use hyperwm_utils::memory::{Mut, Object, Wp, make_shared};
use hyperwm_utils::upcast;

struct FooAttachment {
    counter: Mut<i32>,
}

impl Object for FooAttachment {}
hyperwm_utils::impl_castable!(FooAttachment: dyn IAttachment);
impl IAttachment for FooAttachment {}

impl FooAttachment {
    fn new() -> FooAttachment {
        FooAttachment {
            counter: Mut::new(0),
        }
    }
}

struct BarAttachment {
    counter: Mut<i32>,
}

impl Object for BarAttachment {}
hyperwm_utils::impl_castable!(BarAttachment: dyn IAttachment);
impl IAttachment for BarAttachment {}

impl BarAttachment {
    fn new() -> BarAttachment {
        BarAttachment {
            counter: Mut::new(0),
        }
    }
}

#[test]
fn main() {
    let attachments = AttachmentManager::default();
    assert!(!attachments.has::<FooAttachment>());
    assert!(!attachments.get::<FooAttachment>().valid());
    assert!(!attachments.has::<BarAttachment>());
    assert!(!attachments.get::<BarAttachment>().valid());

    let foo = make_shared(FooAttachment::new());
    attachments.add(upcast!(foo.clone(), dyn IAttachment));
    assert!(attachments.has::<FooAttachment>());
    assert!(!attachments.has::<BarAttachment>());
    foo.counter.set(foo.counter.get() + 1);
    // cant work for now
    // pointers are compared by their control block, so this check works.
    assert!(attachments.get::<FooAttachment>() == foo);
    assert_eq!(attachments.get::<FooAttachment>().counter.get(), 1);

    attachments.add(upcast!(make_shared(BarAttachment::new()), dyn IAttachment));
    assert_eq!(attachments.get::<FooAttachment>().counter.get(), 1);
    assert_eq!(attachments.get::<BarAttachment>().counter.get(), 0);

    let bar: Wp<BarAttachment> = attachments.get::<BarAttachment>().downgrade();
    assert!(bar.valid());
    bar.pin().counter.set(5);

    // test overriding an attachment
    attachments.add(upcast!(make_shared(BarAttachment::new()), dyn IAttachment));
    let new_bar: Wp<BarAttachment> = attachments.get::<BarAttachment>().downgrade();
    assert!(bar != new_bar);
    assert_eq!(attachments.get::<BarAttachment>().counter.get(), 0);

    // should be a noop as this is a different attachment
    attachments.remove(upcast!(make_shared(FooAttachment::new()), dyn IAttachment));
    assert!(attachments.has::<FooAttachment>());
    assert!(attachments.has::<BarAttachment>());

    attachments.remove(upcast!(foo.clone(), dyn IAttachment));
    assert!(!attachments.has::<FooAttachment>());
    assert!(attachments.has::<BarAttachment>());

    attachments.remove_by_type::<BarAttachment>();
    assert!(!attachments.has::<FooAttachment>());
    assert!(!attachments.has::<BarAttachment>());

    assert_eq!(foo.strong_ref(), 1);
    assert!(!bar.valid());
    assert!(!new_bar.valid());
}
