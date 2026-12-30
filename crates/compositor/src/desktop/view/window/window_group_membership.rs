// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit window; docs/DESKTOP.md.
//
// The window is a `Wp<Window>` to the window that holds this member, valid from the end of the window's construction on.
// The group rules are the set of `u16` constants `GROUP_*`.
// `attach` and `detach` are `pub(crate)`.

use hyperwm_utils::memory::{Mut, Object, Sp, Wp};
use hyperwm_utils::string::string::trim;
use hyperwm_utils::string::var_list2::VarList2;

use crate::config::config_value::ConfigValue;
use crate::desktop::state::window_state::window_state;
use crate::desktop::view::group::Group;
use crate::desktop::view::window::window::{Window, WindowState};
use crate::layout::layout_manager::G_LAYOUT_MANAGER;
use crate::log;

/// `GROUP_NONE` of the group rules: effective only during first map, except
/// for the `_ALWAYS` variants.
pub const GROUP_NONE: u16 = 0;
/// Open as new group or add to focused group.
pub const GROUP_SET: u16 = 1 << 0;
/// `GROUP_SET_ALWAYS`.
pub const GROUP_SET_ALWAYS: u16 = 1 << 1;
/// Don't insert to focused group.
pub const GROUP_BARRED: u16 = 1 << 2;
/// `GROUP_LOCK`.
pub const GROUP_LOCK: u16 = 1 << 3;
/// `GROUP_LOCK_ALWAYS`.
pub const GROUP_LOCK_ALWAYS: u16 = 1 << 4;
/// Force enter a group, even if lock is engaged.
pub const GROUP_INVADE: u16 = 1 << 5;
/// Override other rules.
pub const GROUP_OVERRIDE: u16 = 1 << 6;
/// `GROUP_DENY`.
pub const GROUP_DENY: u16 = 1 << 7;

/// The parse group rules.
pub fn parse_group_rules(rule: &str, current_rules: u16) -> u16 {
    let mut current_rules = current_rules;

    if (current_rules & GROUP_OVERRIDE) != 0 || trim(rule) == "group" {
        return current_rules;
    }

    let vars = VarList2::new_str(rule, 0, 's', false, true);
    let mut previous = String::new();

    for value in vars.iter() {
        if value == "group" {
            continue;
        }

        if value == "set" {
            current_rules |= GROUP_SET;
        } else if value == "new" {
            current_rules |= GROUP_SET | GROUP_BARRED;
        } else if value == "lock" {
            current_rules |= GROUP_LOCK;
        } else if value == "invade" {
            current_rules |= GROUP_INVADE;
        } else if value == "barred" {
            current_rules |= GROUP_BARRED;
        } else if value == "deny" {
            current_rules |= GROUP_DENY;
        } else if value == "override" {
            current_rules = GROUP_OVERRIDE;
        } else if value == "unset" {
            current_rules = GROUP_OVERRIDE;
            break;
        } else if value == "always" {
            if previous == "set" || previous == "group" {
                current_rules |= GROUP_SET_ALWAYS;
            } else if previous == "lock" {
                current_rules |= GROUP_LOCK_ALWAYS;
            } else {
                log!(
                    Err,
                    "windowrule `group` does not support `{} always`",
                    previous
                );
            }
        }

        previous = value.to_string();
    }

    current_rules
}

/// The window group membership.
pub struct WindowGroupMembership {
    /// The window.
    window: Wp<Window>,
    /// The group.
    group: Mut<Sp<Group>>,
    /// The rules.
    rules: Mut<u16>,
}

impl Object for WindowGroupMembership {}
hyperwm_utils::impl_castable!(WindowGroupMembership);

impl WindowGroupMembership {
    /// Creates the window group membership.
    pub fn new(window: Wp<Window>) -> WindowGroupMembership {
        WindowGroupMembership {
            window,
            group: Mut::new(Sp::null()),
            rules: Mut::new(GROUP_NONE),
        }
    }

    /// The group.
    pub fn group(&self) -> Sp<Group> {
        self.group.get()
    }

    /// The rules.
    pub fn rules(&self) -> u16 {
        self.rules.get()
    }

    /// Applies the rule.
    pub fn apply_rule(&self, rule: &str) {
        self.rules.set(parse_group_rules(rule, self.rules.get()));
    }

    /// Whether it can be grouped into.
    pub fn can_be_grouped_into(&self, group: &Sp<Group>) -> bool {
        let window = self.window.pin();

        if !group.valid() || window.backend().traits().override_redirect {
            return false;
        }

        thread_local! {
            static ALLOWGROUPMERGE: ConfigValue<i64> = ConfigValue::new("group:merge_groups_on_drag");
        }
        let is_group = self.group.valid();
        let disallow_drag_into_group = G_LAYOUT_MANAGER
            .pin()
            .drag_controller()
            .was_dragging_window()
            && is_group
            && ALLOWGROUPMERGE.with(|v| v.get()) == 0;

        let rules = self.rules.get();
        let first_map = (window.state.get() & WindowState::FIRST_MAP).any();

        !window_state().groups_locked() // global group lock disengaged
            && ((rules & GROUP_INVADE != 0 && first_map) // window ignores local group locks, or
                || (!group.locked() // target unlocked
                    && !(self.group.valid() && self.group.pin().locked()))) // source unlocked or isn't group
            && (rules & GROUP_DENY) == 0 // source is not denied entry
            && !(rules & GROUP_BARRED != 0 && first_map) // group rule doesn't prevent adding window
            && !disallow_drag_into_group // config allows groups to be merged
    }

    /// The attach.
    pub(crate) fn attach(&self, group: &Sp<Group>) {
        self.group.set(group.clone());
    }

    /// The detach.
    pub(crate) fn detach(&self) {
        self.group.reset();
    }
}
