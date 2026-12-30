// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Attachments are keyed by the `TypeId` of the concrete attachment type (through
// `Castable: Any`).
// Removed attachments drop after the map borrow ends (their destructors may call
// out).

//! Typed attachments on buffers.

use std::any::{Any, TypeId};
use std::collections::HashMap;

use hyperwm_utils::memory::{Castable, Mut, Sp, reinterpret_pointer_cast};

/// `IAttachment`: any type that can be attached. Implement it together with
/// `impl_castable!(Foo: dyn IAttachment)` and `impl Object for Foo`.
pub trait IAttachment: Castable {}

/// `AttachmentManager`: at most one attachment per type.
pub struct AttachmentManager {
    attachments: Mut<HashMap<TypeId, Sp<dyn IAttachment>>>,
}

impl Default for AttachmentManager {
    fn default() -> Self {
        Self {
            attachments: Mut::new(HashMap::new()),
        }
    }
}

impl AttachmentManager {
    pub fn has<T: IAttachment>(&self) -> bool {
        self.attachments
            .with(|a| a.contains_key(&TypeId::of::<T>()))
    }

    /// `get<T>()`: the attachment of type `T`, or null.
    pub fn get<T: IAttachment>(&self) -> Sp<T> {
        let it = self
            .attachments
            .with(|a| a.get(&TypeId::of::<T>()).cloned());
        let Some(it) = it else {
            return Sp::null();
        };
        // Reinterpret `Sp<dyn IAttachment>` as `Sp<T>`.
        // This is safe because the attachment was looked up by the `TypeId`
        // of `T`, so it must be an `Sp<T>`.
        reinterpret_pointer_cast::<T, dyn IAttachment>(&it)
    }

    /// `add`: also removes the previous attachment of the same type.
    pub fn add(&self, attachment: Sp<dyn IAttachment>) {
        let att: &dyn IAttachment = &*attachment;
        let key = <dyn IAttachment as Any>::type_id(att);
        let old = self.attachments.borrow_mut().insert(key, attachment);
        drop(old);
    }

    /// `remove`: removes `attachment` if it is the one stored for its type.
    pub fn remove(&self, attachment: Sp<dyn IAttachment>) {
        let att: &dyn IAttachment = &*attachment;
        let key = <dyn IAttachment as Any>::type_id(att);
        let found = self
            .attachments
            .with(|a| a.get(&key).is_some_and(|it| *it == attachment));
        if found {
            let old = self.attachments.borrow_mut().remove(&key);
            drop(old);
        }
    }

    pub fn remove_by_type<T: IAttachment>(&self) {
        let old = self.attachments.borrow_mut().remove(&TypeId::of::<T>());
        drop(old);
    }

    /// `clear`.
    pub fn clear(&self) {
        let old = self.attachments.take();
        drop(old);
    }
}
