// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
//
// Mock of the client runtime that generated code is compiled against in the
// scanner tests: just enough of docs/API.md (and of `hyperwm-utils`) to type
// check the generated code and run its dispatch and send paths. It is
// `include!`d at the root of a crate that declares
// `extern crate self as hyperwm_utils;` and
// `extern crate self as hyperwm_wayland_client;`.

use std::any::Any;
use std::cell::{Cell, RefCell};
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

#[derive(Clone, Debug, PartialEq)]
pub struct Proxy {
    pub id: u32,
}

impl Proxy {
    pub fn id(&self) -> u32 {
        self.id
    }
}

pub enum Argument {
    Int(i32),
    Uint(u32),
    Str(Option<String>),
    Object(Option<Proxy>),
    NewId(Option<Proxy>),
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
        unimplemented!()
    }
    pub fn string(&mut self) -> Option<String> {
        match self.0.pop_front() {
            Some(Argument::Str(v)) => v,
            _ => panic!("kind mismatch"),
        }
    }
    pub fn object(&mut self) -> Option<Proxy> {
        match self.0.pop_front() {
            Some(Argument::Object(v)) => v,
            _ => panic!("kind mismatch"),
        }
    }
    pub fn new_id(&mut self) -> Option<Proxy> {
        match self.0.pop_front() {
            Some(Argument::NewId(v)) => v,
            _ => panic!("kind mismatch"),
        }
    }
    pub fn array(&mut self) -> Vec<u8> {
        unimplemented!()
    }
    pub fn fd(&mut self) -> OwnedFd {
        match self.0.pop_front() {
            Some(Argument::Fd(v)) => v,
            _ => panic!("kind mismatch"),
        }
    }
}

thread_local! {
    static SENT: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn take_sent() -> Vec<String> {
    SENT.with(|s| std::mem::take(&mut *s.borrow_mut()))
}

pub mod proxy {
    use super::*;

    pub type HandlerSlot<F> = Mut<Option<Rc<F>>>;

    pub trait ProxyWrapper: Object + Sized + 'static {
        const INTERFACE: &'static Interface;
        fn base(&self) -> &ProxyBase<Self>;
        fn dispatch(&self, opcode: u16, args: Args);
    }

    pub struct ProxyBase<W: ProxyWrapper> {
        proxy: Proxy,
        destroyed: Cell<bool>,
        data: Mut<Option<Rc<dyn Any>>>,
        this: Wp<W>,
    }

    impl<W: ProxyWrapper> ProxyBase<W> {
        pub fn new(this: &Wp<W>, proxy: Proxy) -> Self {
            ProxyBase {
                proxy,
                destroyed: Cell::new(false),
                data: Mut::default(),
                this: this.clone(),
            }
        }
        pub fn send(&self, opcode: u16, args: Vec<RawArgument>) {
            SENT.with(|s| s.borrow_mut().push(format!("{opcode} {args:?}")));
        }
        pub fn send_destructor(&self, opcode: u16, args: Vec<RawArgument>) {
            self.destroyed.set(true);
            self.send(opcode, args);
        }
        pub fn send_new(
            &self,
            opcode: u16,
            args: Vec<RawArgument>,
            new_interface: Option<&'static Interface>,
            version: Option<u32>,
        ) -> Option<Proxy> {
            let name = new_interface.map_or("-", |i| i.name);
            SENT.with(|s| {
                s.borrow_mut()
                    .push(format!("{opcode} {args:?} -> {name} {version:?}"))
            });
            Some(Proxy { id: 100 })
        }
        pub fn destroy_proxy(&self) {
            self.destroyed.set(true);
        }
        pub fn is_destroyed(&self) -> bool {
            self.destroyed.get()
        }
        pub fn proxy(&self) -> Option<Proxy> {
            Some(self.proxy.clone())
        }
        pub fn version(&self) -> u32 {
            1
        }
        pub fn set_data<T: 'static>(&self, data: T) {
            self.data.set(Some(Rc::new(data)));
        }
        pub fn data<T: Clone + 'static>(&self) -> Option<T> {
            self.data.get().and_then(|d| d.downcast_ref::<T>().cloned())
        }
    }
}
