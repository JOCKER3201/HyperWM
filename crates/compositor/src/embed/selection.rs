// HyperWM (fleet Desktop, docs/DESKTOP.md section
// 4.12): the clipboard and the primary selection for the embedded shell
// (hyperwm-embed's clipboard), on the seat manager's selections (the current and the
// primary selection). A selection the shell offers is a data source of its
// own, as a client's wl_data_source is one; its calls into the
// shell's `SelectionSource` are shell code and run isolated.
//
// Owner (fleet Desktop): unit embed-desktop; docs/DESKTOP.md.

use std::os::fd::OwnedFd;
use std::rc::Rc;

use hyperwm_embed::clipboard::{SelectionInfo, SelectionKind, SelectionOwner, SelectionSource};
use hyperwm_utils::memory::{Mut, Object, Sp, make_shared};
use hyperwm_utils::os::file_descriptor::FileDescriptor;
use hyperwm_utils::upcast;

use crate::embed::isolation::call_shell_code;
use crate::embed::registration::G_EMBED_MANAGER;
use crate::managers::seat_manager::G_SEAT_MANAGER;
use crate::protocols::types::data_device::{DataSourceBase, IDataSource};

/// A selection the shell offers.
pub struct ShellDataSource {
    base: DataSourceBase,
    /// The shell's source (dropping it is shell code: see [`Drop`]).
    source: Mut<Option<Rc<dyn SelectionSource>>>,
    /// The MIME types it offered when it was set.
    mimes: Vec<String>,
    /// Which selection it was set for.
    pub kind: SelectionKind,
}

impl Object for ShellDataSource {}
hyperwm_utils::impl_castable!(ShellDataSource: dyn IDataSource);

impl ShellDataSource {
    /// The shell's source, outside the cell.
    fn source(&self) -> Option<Rc<dyn SelectionSource>> {
        self.source.get()
    }
}

impl Drop for ShellDataSource {
    fn drop(&mut self) {
        let source = self.source.take();
        if source.is_some() && call_shell_code(move || drop(source)).is_none() {
            crate::log!(
                Err,
                "embed: dropping a selection source of the shell panicked"
            );
        }
    }
}

impl IDataSource for ShellDataSource {
    fn data_source_base(&self) -> &DataSourceBase {
        &self.base
    }

    fn mimes(&self) -> Vec<String> {
        self.mimes.clone()
    }

    fn send(&self, mime: &str, fd: FileDescriptor) {
        let Some(source) = self.source() else {
            return;
        };
        let mut fd = fd;
        if !fd.is_valid() {
            return;
        }
        // SAFETY: `take` hands over the descriptor the FileDescriptor owned;
        // nothing else closes it.
        let owned: OwnedFd = unsafe { std::os::fd::FromRawFd::from_raw_fd(fd.take()) };
        let mime = mime.to_string();
        if call_shell_code(move || source.send(&mime, owned)).is_none() {
            crate::log!(Err, "embed: the shell's selection source panicked in send");
        }
    }

    fn accepted(&self, _mime: &str) {
        // A selection has no drag and drop to accept.
    }

    fn cancelled(&self) {
        let Some(source) = self.source() else {
            return;
        };
        if call_shell_code(move || source.cancelled()).is_none() {
            crate::log!(
                Err,
                "embed: the shell's selection source panicked in cancelled"
            );
        }
    }

    fn error(&self, code: u32, msg: &str) {
        crate::log!(
            Err,
            "embed: the shell's selection source got error {code}: {msg}"
        );
    }
}

/// The shell's sources (the seat keeps weak references only).
#[derive(Default)]
pub struct ShellSelections {
    pub(crate) sources: Mut<Vec<Sp<ShellDataSource>>>,
}

/// The seat's current source of `kind`.
fn current(kind: SelectionKind) -> Sp<dyn IDataSource> {
    let Some(seat) = G_SEAT_MANAGER.try_pin() else {
        return Sp::null();
    };
    let selection = seat.selection.borrow();
    match kind {
        SelectionKind::Primary => selection.current_primary_selection.lock(),
        _ => selection.current_selection.lock(),
    }
}

/// Whether `source` is one of the shell's.
fn is_shell_source(source: &Sp<dyn IDataSource>) -> bool {
    G_EMBED_MANAGER
        .try_pin()
        .is_some_and(|mgr| mgr.selections.sources.borrow().iter().any(|s| s == source))
}

/// The current content of a selection.
pub fn selection(kind: SelectionKind) -> Option<SelectionInfo> {
    let source = current(kind);
    let s = source.try_deref()?;
    let owner = if is_shell_source(&source) {
        SelectionOwner::Shell
    } else {
        // A data source does not name its client; the pid stays unknown (0).
        SelectionOwner::Client { pid: 0 }
    };
    Some(SelectionInfo::new(kind, s.mimes(), owner))
}

/// The selections that exist now.
pub fn selections() -> Vec<SelectionInfo> {
    [SelectionKind::Clipboard, SelectionKind::Primary]
        .into_iter()
        .filter_map(selection)
        .collect()
}

/// Asks the owner of a selection to write it in `mime_type` to `fd`.
pub fn read(kind: SelectionKind, mime_type: &str, fd: OwnedFd) -> Result<(), String> {
    let source = current(kind);
    let Some(s) = source.try_deref() else {
        return Err("the selection is empty".into());
    };
    if !s.mimes().iter().any(|m| m == mime_type) {
        return Err(format!("the selection is not offered as {mime_type}"));
    }
    s.send(mime_type, FileDescriptor::from(fd));
    Ok(())
}

/// Makes the shell the owner of a selection (`None` clears it); false
/// without a seat.
pub fn set(kind: SelectionKind, source: Option<Rc<dyn SelectionSource>>) -> bool {
    let Some(seat) = G_SEAT_MANAGER.try_pin() else {
        return false;
    };
    let new: Sp<dyn IDataSource> = match source {
        Some(source) => {
            let mimes = call_shell_code({
                let source = source.clone();
                move || source.mime_types()
            })
            .unwrap_or_default();
            let ours = make_shared(ShellDataSource {
                base: DataSourceBase::default(),
                source: Mut::new(Some(source)),
                mimes,
                kind,
            });
            if let Some(mgr) = G_EMBED_MANAGER.try_pin() {
                mgr.selections.sources.push(ours.clone());
            }
            upcast!(ours, dyn IDataSource)
        }
        None => Sp::null(),
    };
    match kind {
        SelectionKind::Primary => seat.set_current_primary_selection(new),
        _ => seat.set_current_selection(new),
    }
    drop(seat);
    prune();
    true
}

/// Drops the shell's sources the seat no longer holds.
fn prune() {
    let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
        return;
    };
    let clipboard = current(SelectionKind::Clipboard);
    let primary = current(SelectionKind::Primary);
    let gone = mgr.selections.sources.with_mut(|sources| {
        let (kept, gone): (Vec<_>, Vec<_>) = std::mem::take(sources)
            .into_iter()
            .partition(|s| clipboard == *s || primary == *s);
        *sources = kept;
        gone
    });
    drop(mgr);
    drop(gone);
}

/// What goes with a shell object: the selections it owns are cancelled
/// (cleared at the seat) and its sources dropped.
pub(crate) fn drop_shell_selections() {
    for kind in [SelectionKind::Clipboard, SelectionKind::Primary] {
        let source = current(kind);
        if source.valid()
            && is_shell_source(&source)
            && let Some(seat) = G_SEAT_MANAGER.try_pin()
        {
            match kind {
                SelectionKind::Primary => seat.set_current_primary_selection(Sp::null()),
                _ => seat.set_current_selection(Sp::null()),
            }
        }
    }
    let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
        return;
    };
    let sources = mgr.selections.sources.take();
    drop(mgr);
    drop(sources);
}
