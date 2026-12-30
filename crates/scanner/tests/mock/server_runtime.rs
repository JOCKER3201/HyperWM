// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
//
// Mock of the server runtime that generated code is compiled against in the
// scanner tests: just enough of docs/API.md (and of `hyperwm-utils`) to type
// check the generated code and run its dispatch and send paths. It is
// `include!`d at the root of a crate that declares
// `extern crate self as hyperwm_utils;` and
// `extern crate self as hyperwm_wayland_server;`.

use std::any::Any;
use std::cell::RefCell;
use std::os::fd::{OwnedFd, RawFd};
use std::rc::Rc;

pub mod memory {
    use std::cell::RefCell;
    use std::ops::Deref;
    use std::rc::{Rc, Weak};

    pub trait Object: 'static {
        fn destructor(&self) {}
    }

    pub struct Sp<T>(Rc<T>);

    impl<T> Deref for Sp<T> {
        type Target = T;
        fn deref(&self) -> &T {
            &self.0
        }
    }

    pub struct Wp<T>(Weak<T>);

    impl<T> Clone for Wp<T> {
        fn clone(&self) -> Self {
            Wp(self.0.clone())
        }
    }

    impl<T> Wp<T> {
        pub fn try_pin(&self) -> Option<Sp<T>> {
            self.0.upgrade().map(Sp)
        }
    }

    pub fn make_shared_cyclic<T: Object>(construct: impl FnOnce(&Wp<T>) -> T) -> Sp<T> {
        Sp(Rc::new_cyclic(|weak| construct(&Wp(weak.clone()))))
    }

    #[derive(Default)]
    pub struct Mut<T>(RefCell<T>);

    impl<T> Mut<T> {
        pub fn get(&self) -> T
        where
            T: Clone,
        {
            self.0.borrow().clone()
        }

        pub fn set(&self, value: T) {
            *self.0.borrow_mut() = value;
        }
    }
}

use memory::{Mut, Object, Wp};

// ---------------------------------------------------------------- wire

pub struct Interface {
    pub name: &'static str,
    pub version: u32,
    pub requests: &'static [Message],
    pub events: &'static [Message],
}

pub struct Message {
    pub name: &'static str,
    pub signature: &'static str,
    pub types: &'static [Option<&'static Interface>],
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Fixed(pub i32);

#[derive(PartialEq, Debug)]
pub enum RawArgument {
    Int(i32),
    Uint(u32),
    Fixed(Fixed),
    Str(Option<String>),
    Object(u32),
    NewId(u32),
    Array(Vec<u8>),
    Fd(RawFd),
}

#[derive(Clone)]
pub struct Client;

#[derive(Clone)]
pub struct Resource {
    pub id: u32,
}

impl Resource {
    pub fn id(&self) -> u32 {
        self.id
    }
}

pub enum Argument {
    Int(i32),
    Uint(u32),
    Fixed(Fixed),
    Str(Option<String>),
    Object(Option<Resource>),
    NewId(u32),
    Array(Vec<u8>),
    Fd(OwnedFd),
}

pub struct Args(std::collections::VecDeque<Argument>);

impl Args {
    pub fn new(args: Vec<Argument>) -> Args {
        Args(args.into())
    }
    pub fn int(&mut self) -> i32 {
        match self.0.pop_front() {
            Some(Argument::Int(v)) => v,
            _ => panic!("kind mismatch"),
        }
    }
    pub fn uint(&mut self) -> u32 {
        match self.0.pop_front() {
            Some(Argument::Uint(v)) => v,
            _ => panic!("kind mismatch"),
        }
    }
    pub fn fixed(&mut self) -> Fixed {
        match self.0.pop_front() {
            Some(Argument::Fixed(v)) => v,
            _ => panic!("kind mismatch"),
        }
    }
    pub fn string(&mut self) -> Option<String> {
        match self.0.pop_front() {
            Some(Argument::Str(v)) => v,
            _ => panic!("kind mismatch"),
        }
    }
    pub fn object(&mut self) -> Option<Resource> {
        match self.0.pop_front() {
            Some(Argument::Object(v)) => v,
            _ => panic!("kind mismatch"),
        }
    }
    pub fn new_id(&mut self) -> u32 {
        match self.0.pop_front() {
            Some(Argument::NewId(v)) => v,
            _ => panic!("kind mismatch"),
        }
    }
    pub fn array(&mut self) -> Vec<u8> {
        match self.0.pop_front() {
            Some(Argument::Array(v)) => v,
            _ => panic!("kind mismatch"),
        }
    }
    pub fn fd(&mut self) -> OwnedFd {
        match self.0.pop_front() {
            Some(Argument::Fd(v)) => v,
            _ => panic!("kind mismatch"),
        }
    }
}

pub mod protocol {
    use super::Interface;

    pub static WL_DISPLAY_INTERFACE: Interface = Interface {
        name: "wl_display",
        version: 1,
        requests: &[],
        events: &[],
    };
    pub static WL_REGISTRY_INTERFACE: Interface = Interface {
        name: "wl_registry",
        version: 1,
        requests: &[],
        events: &[],
    };
    pub static WL_CALLBACK_INTERFACE: Interface = Interface {
        name: "wl_callback",
        version: 1,
        requests: &[],
        events: &[],
    };
}

// ------------------------------------------------------------- wrapper

thread_local! {
    static POSTED: RefCell<Vec<(u16, Vec<RawArgument>)>> = const { RefCell::new(Vec::new()) };
}

fn take_posted() -> Vec<(u16, Vec<RawArgument>)> {
    POSTED.with(|p| std::mem::take(&mut *p.borrow_mut()))
}

pub mod wrapper {
    use super::*;

    pub type HandlerSlot<F> = Mut<Option<Rc<F>>>;

    pub trait Wrapper: Object + Sized + 'static {
        const INTERFACE: &'static Interface;
        fn base(&self) -> &WrapperBase<Self>;
        fn dispatch(&self, opcode: u16, args: Args);
    }

    pub struct WrapperBase<W: Wrapper> {
        resource: Option<Resource>,
        client: Client,
        version: u32,
        on_destroy: HandlerSlot<dyn Fn(&W)>,
        data: Mut<Option<Rc<dyn Any>>>,
        this: Wp<W>,
    }

    impl<W: Wrapper> WrapperBase<W> {
        pub fn new(this: &Wp<W>, client: &Client, version: u32, id: u32) -> Self {
            WrapperBase {
                resource: Some(Resource { id }),
                client: client.clone(),
                version,
                on_destroy: Mut::default(),
                data: Mut::default(),
                this: this.clone(),
            }
        }
        pub fn from_resource(_resource: &Resource) -> memory::Sp<W> {
            unimplemented!("not needed by the mock")
        }
        pub fn set_on_destroy(&self, h: impl Fn(&W) + 'static) {
            self.on_destroy.set(Some(Rc::new(h)));
        }
        pub fn set_data<T: 'static>(&self, data: T) {
            self.data.set(Some(Rc::new(data)));
        }
        pub fn data<T: Clone + 'static>(&self) -> Option<T> {
            self.data.get().and_then(|d| d.downcast_ref::<T>().cloned())
        }
        pub fn resource(&self) -> Option<Resource> {
            self.resource.clone()
        }
        pub fn client(&self) -> Client {
            self.client.clone()
        }
        pub fn version(&self) -> u32 {
            self.version
        }
        pub fn error(&self, code: impl Into<u32>, _message: &str) {
            let _ = code.into();
        }
        pub fn no_memory(&self) {}
        pub fn post(&self, opcode: u16, args: Vec<RawArgument>) {
            POSTED.with(|p| p.borrow_mut().push((opcode, args)));
        }
        pub fn object_id<O: Wrapper>(object: Option<&O>) -> u32 {
            object
                .and_then(|o| o.base().resource())
                .map_or(0, |r| r.id())
        }
        pub fn destructor(&self) {
            let _ = &self.this;
        }
    }
}
