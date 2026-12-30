// Ported from hyper-shell (Apache-2.0), commit fd0c645:
//   crates/hyper-shell/src/recents/recents.rs (`Recents`' store: `pending_desks`, `next_desk_token`, `resolved_desks`,
//   `add_desk`, `remove_desk`, `keep_desk_number`, `clear_desks`, `all_pending`)
//   crates/hyper-shell/src/recents/recents/tests.rs (`desks_made_here_get_keys_from_tokens_and_are_kept_per_output`,
//   `resolved_desks_are_the_logic_s_resolve_pending_with_the_rules_ranges`)
// See LICENSES/Apache-2.0.txt and NOTICE.
//
// PORT: the store is plain data owned by `Overviews` (shared by every output, as the module's store is); the memo
// `resolved_desks` is `DeskStore::resolved`, recomputed by its caller when the workspaces, the ranges or the store
// change. The module's windows, IPC target, played drags and thumbnails are not part of HyperWM's overview (no
// layer windows, no captures; the dev IPC is the shell's).
//
// Owner (fleet Overview): unit overview-model; docs/OVERVIEW.md section 12. The architect wrote the type.

//! The desks made with the add-desk buttons that have no workspace yet.

use std::collections::BTreeMap;

use crate::model::desks::{PendingDesk, Workspace, resolve_pending};
use crate::model::ranges::Ranges;

/// The pending desks of every output (`pendingDesks`: per output name, oldest first, `screen` `None`) and the next
/// token (`nextDeskToken`, from 1, shared by every output).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeskStore {
    pub pending_desks: BTreeMap<String, Vec<PendingDesk>>,
    pub next_desk_token: i64,
}

impl Default for DeskStore {
    fn default() -> Self {
        DeskStore {
            pending_desks: BTreeMap::new(),
            next_desk_token: 1,
        }
    }
}

impl DeskStore {
    /// `addDesk(screen, id)`: a desk on `screen` that will be workspace `id`; its key (`new:<token>`).
    pub fn add_desk(&mut self, screen: &str, id: i64) -> String {
        let token = self.next_desk_token;
        self.next_desk_token += 1;
        let key = format!("new:{token}");
        self.pending_desks
            .entry(screen.to_owned())
            .or_default()
            .push(PendingDesk {
                key: key.clone(),
                token,
                id,
                screen: None,
            });
        key
    }

    /// `removeDesk(screen, key)`.
    pub fn remove_desk(&mut self, screen: &str, key: &str) {
        let Some(list) = self.pending_desks.get_mut(screen) else {
            return;
        };
        list.retain(|entry| entry.key != key);
    }

    /// `keepDeskNumber(screen, key, id)`: changes the number only when an entry with that key has another one.
    pub fn keep_desk_number(&mut self, screen: &str, key: &str, id: i64) {
        let Some(list) = self.pending_desks.get_mut(screen) else {
            return;
        };
        if !list.iter().any(|entry| entry.key == key && entry.id != id) {
            return;
        }
        for entry in list.iter_mut().filter(|entry| entry.key == key) {
            entry.id = id;
        }
    }

    /// `clearDesks(screen)`.
    pub fn clear_desks(&mut self, screen: &str) {
        if let Some(list) = self.pending_desks.get_mut(screen) {
            list.clear();
        }
    }

    /// `resolvedDesks`: every entry with `screen` set, by token, through `desks::resolve_pending` with the monitors'
    /// ranges, grouped by output again.
    pub fn resolved(
        &self,
        workspaces: &[Workspace],
        ranges: &Ranges,
    ) -> BTreeMap<String, Vec<PendingDesk>> {
        let mut entries: Vec<PendingDesk> = self
            .pending_desks
            .iter()
            .flat_map(|(screen, list)| {
                list.iter().map(move |entry| PendingDesk {
                    screen: Some(screen.clone()),
                    ..entry.clone()
                })
            })
            .collect();
        entries.sort_by_key(|entry| entry.token);
        let range_of = |screen: Option<&str>| screen.and_then(|screen| ranges.get(screen).copied());
        let mut resolved: BTreeMap<String, Vec<PendingDesk>> = BTreeMap::new();
        for entry in resolve_pending(workspaces, &entries, Some(&range_of)) {
            resolved
                .entry(entry.screen.clone().unwrap_or_default())
                .or_default()
                .push(entry);
        }
        resolved
    }

    /// `allPending()`: every output's resolved desks together.
    pub fn all_pending(resolved: &BTreeMap<String, Vec<PendingDesk>>) -> Vec<PendingDesk> {
        resolved.values().flatten().cloned().collect()
    }
}
