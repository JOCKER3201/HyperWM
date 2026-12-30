// HyperWM: identifiers of the embedding interface.

//! Identifiers.
//!
//! Identifiers the host hands out stay valid for the lifetime of the object
//! they name and are not reused while the compositor runs. Identifiers the
//! shell chooses ([`ElementId`], [`ImageId`]) are unique within one shell
//! instance; a restarted shell starts over.

macro_rules! id_type {
    ($(#[$meta:meta])* $name:ident($inner:ty)) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(pub $inner);
    };
}

id_type!(
    /// An output: the monitor id.
    OutputId(i64)
);

id_type!(
    /// A window: the value hyperctl prints as its address, which dispatchers
    /// accept as `address:0x<hex>`.
    WindowId(u64)
);

id_type!(
    /// A workspace: the workspace id; special
    /// workspaces have negative ids.
    WorkspaceId(i64)
);

id_type!(
    /// A layer-shell surface of a client: its address as hyperctl prints it.
    LayerId(u64)
);

id_type!(
    /// A scene element of the shell, chosen by the shell.
    ElementId(u64)
);

id_type!(
    /// An image of the shell, chosen by the shell.
    ImageId(u64)
);

id_type!(
    /// An input device.
    DeviceId(u64)
);

id_type!(
    /// An idle inhibitor (a client's or the shell's own).
    InhibitorId(u64)
);

id_type!(
    /// An idle timeout the shell registered.
    IdleTimeoutId(u64)
);

id_type!(
    /// An input grab of the shell (a popup grab).
    GrabId(u64)
);

id_type!(
    /// A window effect in progress.
    EffectId(u64)
);

id_type!(
    /// A watch of a file descriptor on the compositor's event loop (contract
    /// 1.5, [`crate::event_loop`]).
    FdWatchId(u64)
);

id_type!(
    /// A timer on the compositor's event loop (contract 1.5,
    /// [`crate::event_loop`]).
    TimerId(u64)
);
