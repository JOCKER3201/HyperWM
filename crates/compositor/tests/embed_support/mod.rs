// HyperWM test support (unit embed): the test shell of
// tests/embed.rs and tests/embed_isolation.rs. The test shell registers
// through hyperwm-embed.

// Each test target uses part of the shell.
#![allow(dead_code)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use hyperwm_compositor::config::config_value::{ConfigData, ConfigSlot, set_populate_hook};
use hyperwm_config::values::config_values::config_values;
use hyperwm_config::values::types::bool_value::BoolValue;
use hyperwm_config::values::types::color_value::ColorValue;
use hyperwm_config::values::types::float_value::FloatValue;
use hyperwm_config::values::types::int_value::IntValue;
use hyperwm_config::values::types::string_value::StringValue;
use hyperwm_embed::{
    Event, Host, InputDisposition, InputEvent, Registration, RestartPolicy, Shell, ShellFactory,
    Snapshot,
};
use hyperwm_utils::memory::dynamic_pointer_cast;

/// What happened to the shells, in order.
#[derive(Default)]
pub struct Log {
    /// Lines such as `created 0`, `registered 0`, `event 0 begin`,
    /// `event 0 end`, `unregistering 0`, `dropped 0`.
    pub entries: Vec<String>,
    /// Events by shell instance.
    pub events: Vec<(usize, Event)>,
    /// The snapshot each instance registered with.
    pub snapshots: Vec<(usize, Snapshot)>,
    /// The host each instance received.
    pub hosts: Vec<(usize, Rc<dyn Host>)>,
    /// Input events offered, by shell instance.
    pub inputs: Vec<(usize, InputEvent)>,
}

impl Log {
    /// The events instance `id` received.
    pub fn events_of(&self, id: usize) -> Vec<Event> {
        self.events
            .iter()
            .filter(|(i, _)| *i == id)
            .map(|(_, e)| e.clone())
            .collect()
    }

    /// The snapshot of instance `id`.
    pub fn snapshot_of(&self, id: usize) -> Snapshot {
        self.snapshots
            .iter()
            .find(|(i, _)| *i == id)
            .map(|(_, s)| s.clone())
            .expect("instance registered")
    }

    /// The input events instance `id` was offered.
    pub fn inputs_of(&self, id: usize) -> Vec<InputEvent> {
        self.inputs
            .iter()
            .filter(|(i, _)| *i == id)
            .map(|(_, e)| e.clone())
            .collect()
    }

    /// The host of the newest instance.
    pub fn host(&self) -> Rc<dyn Host> {
        self.hosts
            .last()
            .map(|(_, h)| h.clone())
            .expect("a shell registered")
    }

    /// How many shell objects the factory created.
    pub fn created(&self) -> usize {
        self.entries
            .iter()
            .filter(|e| e.starts_with("created "))
            .count()
    }
}

/// Shared log.
pub type SharedLog = Rc<RefCell<Log>>;

/// Hook on registration: instance, host, snapshot.
pub type RegisteredHook = Box<dyn Fn(usize, &Rc<dyn Host>, &Snapshot)>;
/// Hook on an event: instance, host, event.
pub type EventHook = Box<dyn Fn(usize, &Rc<dyn Host>, &Event)>;
/// Hook on creation: instance.
pub type CreateHook = Box<dyn Fn(usize)>;
/// Hook on the registration the shell returns: instance, registration.
pub type RegistrationHook = Box<dyn Fn(usize, &mut Registration)>;
/// Hook in the shell object's `Drop`: instance.
pub type DropHook = Box<dyn Fn(usize)>;
/// Hook on an offered input event: instance, host, event; returns the
/// answer.
pub type InputHook = Box<dyn Fn(usize, &Rc<dyn Host>, &InputEvent) -> InputDisposition>;

/// What the test shell does besides logging.
#[derive(Default)]
pub struct Hooks {
    pub on_create: Option<CreateHook>,
    pub on_registered: Option<RegisteredHook>,
    pub on_event: Option<EventHook>,
    pub on_registration: Option<RegistrationHook>,
    pub on_drop: Option<DropHook>,
    pub on_input: Option<InputHook>,
}

/// The test shell.
pub struct TestShell {
    id: usize,
    log: SharedLog,
    hooks: Rc<Hooks>,
    host: Option<Rc<dyn Host>>,
}

impl Shell for TestShell {
    fn registration(&self) -> Registration {
        let mut registration = Registration::new("test-shell");
        registration.features.lock_screen = true;
        if let Some(hook) = &self.hooks.on_registration {
            hook(self.id, &mut registration);
        }
        registration
    }

    fn registered(&mut self, host: Rc<dyn Host>, snapshot: Snapshot) {
        {
            let mut log = self.log.borrow_mut();
            log.entries.push(format!("registered {}", self.id));
            log.snapshots.push((self.id, snapshot.clone()));
            log.hosts.push((self.id, host.clone()));
        }
        self.host = Some(host.clone());
        if let Some(hook) = &self.hooks.on_registered {
            hook(self.id, &host, &snapshot);
        }
    }

    fn event(&mut self, event: &Event) {
        {
            let mut log = self.log.borrow_mut();
            log.entries.push(format!("event {} begin", self.id));
            log.events.push((self.id, event.clone()));
        }
        if let Some(hook) = &self.hooks.on_event {
            let host = self.host.clone().expect("registered before events");
            hook(self.id, &host, event);
        }
        self.log
            .borrow_mut()
            .entries
            .push(format!("event {} end", self.id));
    }

    fn input(&mut self, event: &InputEvent) -> InputDisposition {
        self.log.borrow_mut().inputs.push((self.id, event.clone()));
        match &self.hooks.on_input {
            Some(hook) => {
                let host = self.host.clone().expect("registered before input");
                hook(self.id, &host, event)
            }
            None => InputDisposition::Pass,
        }
    }

    fn unregistering(&mut self) {
        self.log
            .borrow_mut()
            .entries
            .push(format!("unregistering {}", self.id));
    }
}

impl Drop for TestShell {
    fn drop(&mut self) {
        self.log
            .borrow_mut()
            .entries
            .push(format!("dropped {}", self.id));
        if let Some(hook) = &self.hooks.on_drop {
            hook(self.id);
        }
    }
}

/// A factory of test shells numbered from 0, logging into `log`.
pub fn factory(log: &SharedLog, hooks: Hooks) -> ShellFactory {
    let log = log.clone();
    let hooks = Rc::new(hooks);
    let next = Rc::new(Cell::new(0usize));
    Rc::new(move || {
        let id = next.get();
        next.set(id + 1);
        log.borrow_mut().entries.push(format!("created {id}"));
        if let Some(hook) = &hooks.on_create {
            hook(id);
        }
        Box::new(TestShell {
            id,
            log: log.clone(),
            hooks: hooks.clone(),
            host: None,
        })
    })
}

/// A new shared log.
pub fn new_log() -> SharedLog {
    Rc::new(RefCell::new(Log::default()))
}

/// The default policy (five restarts within a minute).
pub fn default_policy() -> RestartPolicy {
    RestartPolicy::default()
}

/// Serves every option of the table with its default on this thread (the
/// executor reads options; the configuration manager is not needed for these tests).
pub fn install_default_options() {
    let values = config_values();
    set_populate_hook(Some(Rc::new(move |name: &str| {
        let v = values.iter().find(|v| v.name() == name)?;
        let data = if let Some(b) = dynamic_pointer_cast::<BoolValue, _>(v).try_deref() {
            ConfigData::Bool(b.default_val())
        } else if let Some(i) = dynamic_pointer_cast::<IntValue, _>(v).try_deref() {
            ConfigData::Int(i.default_val())
        } else if let Some(c) = dynamic_pointer_cast::<ColorValue, _>(v).try_deref() {
            ConfigData::Int(c.default_val())
        } else if let Some(f) = dynamic_pointer_cast::<FloatValue, _>(v).try_deref() {
            ConfigData::Float(f.default_val())
        } else {
            // Other types (gradients, vectors, custom values) are not read
            // by these tests.
            let s = dynamic_pointer_cast::<StringValue, _>(v);
            ConfigData::String(s.try_deref()?.default_val())
        };
        Some(ConfigSlot::shared(data, false))
    })));
}
