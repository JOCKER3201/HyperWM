// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit seat-pointer-devices; docs/DESKTOP.md.
//
// The event structs are module-level `Keyboard*Event` types.
// The data members of the base live in `KeyboardBase`; the methods that implementors need not provide are default trait methods that are never overridden (docs/CONVENTIONS.md, section 6).
// `xkb_keymap*` and `xkb_state*` are `Option<Rc<..>>` of hyperwm-xkb (the reference counts of libxkbcommon); `i_keyboard_clear_manually_allocd` drops them.
// `i_keyboard_destructor` releases the base's resources; every implementor calls it at the end of its `Object::destructor`.
// A null keymap or state passed to libxkbcommon would crash it; here the method panics with its own name.

use std::rc::Rc;

use hyperwm_protocols::wayland;
use hyperwm_utils::memory::{Mut, Sp, Wp};
use hyperwm_utils::os::file_descriptor::FileDescriptor;
use hyperwm_utils::signal::SignalT;
use hyperwm_utils::string::var_list::VarList;
use hyperwm_wayland_server::Client;
use hyperwm_xkb::keymap::{
    Keymap, xkb_keymap_get_as_string, xkb_keymap_layout_get_name, xkb_keymap_led_get_index,
    xkb_keymap_mod_get_index, xkb_keymap_new_from_file, xkb_keymap_new_from_names2,
    xkb_keymap_num_layouts,
};
use hyperwm_xkb::state::{
    State as XkbState, xkb_state_layout_index_is_active, xkb_state_led_index_is_active,
    xkb_state_new, xkb_state_serialize_layout, xkb_state_serialize_mods, xkb_state_update_key,
    xkb_state_update_mask,
};
use hyperwm_xkb::{
    RuleNames, XKB_CONTEXT_NO_FLAGS, XKB_KEY_DOWN, XKB_KEY_UP, XKB_KEYMAP_COMPILE_NO_FLAGS,
    XKB_KEYMAP_FORMAT_TEXT_V1, XKB_KEYMAP_FORMAT_TEXT_V2, XKB_LED_NAME_CAPS, XKB_LED_NAME_NUM,
    XKB_LED_NAME_SCROLL, XKB_MOD_INVALID, XKB_MOD_NAME_ALT, XKB_MOD_NAME_CAPS, XKB_MOD_NAME_CTRL,
    XKB_MOD_NAME_LOGO, XKB_MOD_NAME_MOD2, XKB_MOD_NAME_MOD3, XKB_MOD_NAME_MOD4, XKB_MOD_NAME_MOD5,
    XKB_MOD_NAME_NUM, XKB_MOD_NAME_SHIFT, XKB_STATE_LAYOUT_EFFECTIVE, XKB_STATE_MODS_DEPRESSED,
    XKB_STATE_MODS_LATCHED, XKB_STATE_MODS_LOCKED,
};

use crate::devices::i_hid::{HidCapabilityType, HidType, IHID};
use crate::input::keys::{
    MODIFIER_ALT, MODIFIER_CAPS, MODIFIER_CTRL, MODIFIER_META, MODIFIER_MOD2, MODIFIER_MOD3,
    MODIFIER_MOD5, MODIFIER_NONE, MODIFIER_SHIFT, ModifierMask,
};
use crate::log;

const LED_COUNT: usize = 3;

const MODNAMES: [&str; 8] = [
    XKB_MOD_NAME_SHIFT,
    XKB_MOD_NAME_CAPS,
    XKB_MOD_NAME_CTRL,
    XKB_MOD_NAME_ALT,
    XKB_MOD_NAME_NUM,
    "Mod3",
    XKB_MOD_NAME_LOGO,
    "Mod5",
];

const LEDNAMES: [&str; 3] = [XKB_LED_NAME_NUM, XKB_LED_NAME_CAPS, XKB_LED_NAME_SCROLL];

/// The address of `this`, for the logs.
fn addr_of<T: ?Sized>(this: &T) -> usize {
    this as *const T as *const () as usize
}

/// The XKB rule names from the rule strings (each is never null).
fn rule_names(rules: &StringRuleNames) -> RuleNames {
    RuleNames {
        rules: Some(rules.rules.clone()),
        model: Some(rules.model.clone()),
        layout: Some(rules.layout.clone()),
        variant: Some(rules.variant.clone()),
        options: Some(rules.options.clone()),
    }
}

/// The `mmap`/`memcpy`/`munmap` of a keymap string into the read-write
/// descriptor of a shm pair (`len + 1` bytes, the trailing NUL left zero).
fn write_keymap(rw: &FileDescriptor, text: &str) -> bool {
    let len = text.len() + 1;
    // SAFETY: `rw` is open for this call.
    let fd = unsafe { std::os::fd::BorrowedFd::borrow_raw(rw.get()) };
    // SAFETY: a fresh shared mapping of a file only this function touches;
    // it is unmapped before returning and nothing else aliases it.
    unsafe {
        let Ok(ptr) = rustix::mm::mmap(
            std::ptr::null_mut(),
            len,
            rustix::mm::ProtFlags::READ | rustix::mm::ProtFlags::WRITE,
            rustix::mm::MapFlags::SHARED,
            fd,
            0,
        ) else {
            return false;
        };
        std::ptr::copy_nonoverlapping(text.as_ptr(), ptr as *mut u8, text.len());
        let _ = rustix::mm::munmap(ptr, len);
    }
    true
}

/// The keyboard interface.
///
/// Implementors also implement [`IHID`]: `get_capabilities` and `get_type`
/// with [`i_keyboard_get_capabilities_base`] and [`i_keyboard_get_type_base`]
/// (the keyboard's overrides), and call [`i_keyboard_destructor`] from their
/// `Object::destructor`.
pub trait IKeyboard: IHID {
    /// The embedded data members (`KeyboardBase`).
    fn keyboard_base(&self) -> &KeyboardBase;

    /// Whether the device is virtual.
    fn is_virtual(&self) -> bool;

    /// The client the device belongs to, if any.
    fn get_client(&self) -> Option<Client> {
        None
    }

    /// Whether the device is the embedded shell's virtual keyboard (contract
    /// 1.9, `devices::shell_keyboard`), whose keys skip the hotkeys and key
    /// bindings.
    fn is_shell_keyboard(&self) -> bool {
        false
    }

    /// The backend keyboard.
    fn backend_device(&self) -> Sp<dyn hyperwm_backend::input::input::IKeyboard>;

    /// Sets the keymap.
    fn set_keymap(&self, rules: &StringRuleNames) {
        let kb = self.keyboard_base();
        if kb.keymap_overridden.get() {
            log!(Debug, "Ignoring set_keymap: keymap is overridden");
            return;
        }

        kb.current_rules.set(rules.clone());
        let mut xkbrules = rule_names(rules);

        let Some(context) = hyperwm_xkb::context::xkb_context_new(XKB_CONTEXT_NO_FLAGS) else {
            log!(Err, "set_keymap: CONTEXT null??");
            return;
        };

        i_keyboard_clear_manually_allocd(kb);

        log!(
            Debug,
            "Attempting to create a keymap for layout {} with variant {} (rules: {}, model: {}, options: {})",
            rules.layout,
            rules.variant,
            rules.rules,
            rules.model,
            rules.options
        );

        let file_path = kb.xkb_file_path.get();
        if !file_path.is_empty() {
            let current_config_path = crate::config::config_manager::mgr()
                .expect("Config::mgr() is null")
                .current_config_path();
            let path =
                crate::helpers::misc_functions::absolute_path(&file_path, &current_config_path);

            match std::fs::File::open(&path) {
                Err(_) => log!(Err, "Cannot open input:kb_file= file for reading"),
                Ok(mut keymapfile) => {
                    kb.xkb_keymap.set(xkb_keymap_new_from_file(
                        &context,
                        Some(&mut keymapfile),
                        XKB_KEYMAP_FORMAT_TEXT_V2,
                        XKB_KEYMAP_COMPILE_NO_FLAGS,
                    ));
                }
            }
        }

        if kb.xkb_keymap.borrow().is_none() {
            kb.xkb_keymap.set(xkb_keymap_new_from_names2(
                &context,
                Some(&xkbrules),
                XKB_KEYMAP_FORMAT_TEXT_V2,
                XKB_KEYMAP_COMPILE_NO_FLAGS,
            ));
        }

        if kb.xkb_keymap.borrow().is_none() {
            crate::error_overlay::overlay::overlay().pin().queue_error(format!(
                "Invalid keyboard layout passed. ( rules: {}, model: {}, variant: {}, options: {}, layout: {} )",
                rules.rules, rules.model, rules.variant, rules.options, rules.layout
            ));

            log!(
                Err,
                "Keyboard layout {} with variant {} (rules: {}, model: {}, options: {}) couldn't have been loaded.",
                rules.layout,
                rules.variant,
                rules.rules,
                rules.model,
                rules.options
            );
            xkbrules = RuleNames::default();

            {
                let mut current = kb.current_rules.borrow_mut();
                current.rules = String::new();
                current.model = String::new();
                current.variant = String::new();
                current.options = String::new();
                current.layout = "us".to_string();
            }

            kb.xkb_keymap.set(xkb_keymap_new_from_names2(
                &context,
                Some(&xkbrules),
                XKB_KEYMAP_FORMAT_TEXT_V2,
                XKB_KEYMAP_COMPILE_NO_FLAGS,
            ));
        }

        self.update_xkb_translation_state(kb.xkb_keymap.get());

        let numlockon = crate::config::config_manager::mgr()
            .expect("Config::mgr() is null")
            .get_device_int(
                &self.hid_base().config_name.get(),
                "numlock_by_default",
                "input:numlock_by_default",
            );

        if numlockon == 1 {
            // lock numlock
            let idx = xkb_keymap_mod_get_index(
                kb.xkb_keymap
                    .get()
                    .as_deref()
                    .expect("set_keymap: null keymap"),
                XKB_MOD_NAME_NUM,
            );

            if idx != XKB_MOD_INVALID {
                kb.modifiers_state.borrow_mut().locked |= 1u32 << idx;
            }

            // 0 to avoid mods getting stuck if depressed during reload
            let state = kb.modifiers_state.get();
            self.update_modifiers(0, 0, state.locked, state.group);
        }

        let keymap = kb.xkb_keymap.get();
        let keymap = keymap.as_deref().expect("set_keymap: null keymap");
        for (i, name) in LEDNAMES.iter().enumerate().take(LEDNAMES.len().min(3)) {
            let idx = xkb_keymap_led_get_index(keymap, name);
            kb.led_indexes.borrow_mut()[i] = idx;
            log!(
                Debug,
                "xkb: LED index {} (name {}) got index {}",
                i,
                name,
                idx
            );
        }

        for (i, name) in MODNAMES.iter().enumerate().take(MODNAMES.len().min(8)) {
            let idx = xkb_keymap_mod_get_index(keymap, name);
            kb.mod_indexes.borrow_mut()[i] = idx;
            log!(
                Debug,
                "xkb: Mod index {} (name {}) got index {}",
                i,
                name,
                idx
            );
        }

        self.update_keymap_fd();

        crate::managers::seat_manager::G_SEAT_MANAGER
            .pin()
            .update_active_keyboard_data();
    }

    /// Sets the XKB translation state from `keymap` (none by default).
    fn update_xkb_translation_state(&self, keymap: Option<Rc<Keymap>>) {
        let kb = self.keyboard_base();

        let old = (
            kb.xkb_static_state.replace(None),
            kb.xkb_state.replace(None),
            kb.xkb_sym_state.replace(None),
        );

        if let Some(keymap) = keymap {
            log!(
                Debug,
                "Updating keyboard {:x}'s translation state from a provided keymap",
                addr_of(self)
            );
            kb.xkb_static_state.set(Some(xkb_state_new(&keymap)));
            kb.xkb_state.set(Some(xkb_state_new(&keymap)));
            kb.xkb_sym_state.set(Some(xkb_state_new(&keymap)));
            drop(old);
            return;
        }

        drop(old);
        let keymap_ = kb.xkb_keymap.get();
        let state = kb.xkb_state.get();
        let layoutsnum = xkb_keymap_num_layouts(
            keymap_
                .as_deref()
                .expect("update_xkb_translation_state: null keymap"),
        );

        let pcontext = hyperwm_xkb::context::xkb_context_new(XKB_CONTEXT_NO_FLAGS);
        let Some(pcontext) = pcontext else {
            log!(Err, "update_xkb_translation_state: context null");
            return;
        };

        for i in 0..layoutsnum {
            // the state was reset above: libxkbcommon would dereference the null state.
            let active = xkb_state_layout_index_is_active(
                state
                    .as_deref()
                    .expect("update_xkb_translation_state: null state"),
                i,
                XKB_STATE_LAYOUT_EFFECTIVE,
            ) == 1;
            if active {
                log!(
                    Debug,
                    "Updating keyboard {:x}'s translation state from an active index {}",
                    addr_of(self),
                    i
                );

                let current = kb.current_rules.get();
                let keyboard_layouts = VarList::new(&current.layout, 0, ',', false);
                let keyboard_models = VarList::new(&current.model, 0, ',', false);
                let keyboard_variants = VarList::new(&current.variant, 0, ',', false);

                let layout = keyboard_layouts.get(i as usize % keyboard_layouts.size());
                let model = keyboard_models.get(i as usize % keyboard_models.size());
                let variant = keyboard_variants.get(i as usize % keyboard_variants.size());

                let mut rules = RuleNames {
                    rules: Some(String::new()),
                    model: Some(model),
                    layout: Some(layout),
                    variant: Some(variant),
                    options: Some(String::new()),
                };

                let mut keymap = xkb_keymap_new_from_names2(
                    &pcontext,
                    Some(&rules),
                    XKB_KEYMAP_FORMAT_TEXT_V2,
                    XKB_KEYMAP_COMPILE_NO_FLAGS,
                );

                if keymap.is_none() {
                    log!(
                        Err,
                        "update_xkb_translation_state: keymap failed 1, fallback without model/variant"
                    );
                    rules.model = Some(String::new());
                    rules.variant = Some(String::new());
                    keymap = xkb_keymap_new_from_names2(
                        &pcontext,
                        Some(&rules),
                        XKB_KEYMAP_FORMAT_TEXT_V2,
                        XKB_KEYMAP_COMPILE_NO_FLAGS,
                    );
                }

                if keymap.is_none() {
                    log!(
                        Err,
                        "update_xkb_translation_state: keymap failed 2, fallback to us"
                    );
                    rules.layout = Some("us".to_string());
                    keymap = xkb_keymap_new_from_names2(
                        &pcontext,
                        Some(&rules),
                        XKB_KEYMAP_FORMAT_TEXT_V2,
                        XKB_KEYMAP_COMPILE_NO_FLAGS,
                    );
                }

                let keymap = keymap.expect("update_xkb_translation_state: null keymap");
                kb.xkb_state.set(Some(xkb_state_new(&keymap)));
                kb.xkb_static_state.set(Some(xkb_state_new(&keymap)));
                kb.xkb_sym_state.set(Some(xkb_state_new(&keymap)));

                return;
            }
        }

        log!(
            Debug,
            "Updating keyboard {:x}'s translation state from an unknown index",
            addr_of(self)
        );

        let rules = rule_names(&kb.current_rules.get());

        let newkeymap = xkb_keymap_new_from_names2(
            &pcontext,
            Some(&rules),
            XKB_KEYMAP_FORMAT_TEXT_V2,
            XKB_KEYMAP_COMPILE_NO_FLAGS,
        )
        .expect("update_xkb_translation_state: null keymap");

        kb.xkb_state.set(Some(xkb_state_new(&newkeymap)));
        kb.xkb_static_state.set(Some(xkb_state_new(&newkeymap)));
        kb.xkb_sym_state.set(Some(xkb_state_new(&newkeymap)));
    }

    /// The active layout index.
    fn get_active_layout_index(&self) -> Option<u32> {
        let kb = self.keyboard_base();
        let keymap = kb
            .xkb_keymap
            .get()
            .expect("get_active_layout_index: null keymap");
        let state = kb
            .xkb_state
            .get()
            .expect("get_active_layout_index: null state");
        let layoutsnum = xkb_keymap_num_layouts(&keymap);

        (0..layoutsnum)
            .find(|&i| xkb_state_layout_index_is_active(&state, i, XKB_STATE_LAYOUT_EFFECTIVE) == 1)
    }

    /// The active layout.
    fn get_active_layout(&self) -> String {
        let kb = self.keyboard_base();
        let keymap = kb.xkb_keymap.get().expect("get_active_layout: null keymap");
        let state = kb.xkb_state.get().expect("get_active_layout: null state");
        let layoutsnum = xkb_keymap_num_layouts(&keymap);

        for i in 0..layoutsnum {
            if xkb_state_layout_index_is_active(&state, i, XKB_STATE_LAYOUT_EFFECTIVE) == 1 {
                let layoutname = xkb_keymap_layout_get_name(&keymap, i);

                if let Some(layoutname) = layoutname {
                    return layoutname.to_string();
                }
                return "error".to_string();
            }
        }

        "none".to_string()
    }

    /// The LEDs.
    fn get_leds(&self) -> Option<u32> {
        let kb = self.keyboard_base();
        let state = kb.xkb_state.get()?;

        let mut leds = 0u32;
        let indexes = kb.led_indexes.get();
        for (i, idx) in indexes
            .iter()
            .enumerate()
            .take(LED_COUNT.min(indexes.len()))
        {
            if xkb_state_led_index_is_active(&state, *idx) != 0 {
                leds |= 1 << i;
            }
        }

        Some(leds)
    }

    fn update_leds(&self) {
        let leds = self.get_leds();

        let Some(leds) = leds else {
            return;
        };

        self.update_leds_to(leds);
    }

    fn update_leds_to(&self, leds: u32) {
        let kb = self.keyboard_base();
        if kb.xkb_state.borrow().is_none() {
            return;
        }

        if self.is_virtual()
            && crate::managers::input::input_manager::G_INPUT_MANAGER
                .pin()
                .should_ignore_virtual_keyboard(kb.self_.lock())
        {
            return;
        }

        let backend_device = self.backend_device();
        if backend_device.is_null() {
            return;
        }

        backend_device.update_leds(leds);
    }

    /// The modifiers.
    fn get_modifiers(&self) -> ModifierMask {
        let kb = self.keyboard_base();
        let state = kb.modifiers_state.get();
        let mod_mask = state.depressed | state.latched;
        let keymap = kb.xkb_keymap.get();
        let get_mod_state = |xkb_mod_name: &str| -> bool {
            let idx = xkb_keymap_mod_get_index(
                keymap.as_deref().expect("get_modifiers: null keymap"),
                xkb_mod_name,
            );

            if idx == XKB_MOD_INVALID {
                return false;
            }

            (mod_mask & (1u32 << idx)) > 0
        };

        let mut mask = MODIFIER_NONE;
        if get_mod_state(XKB_MOD_NAME_ALT) {
            mask |= MODIFIER_ALT;
        }
        if get_mod_state(XKB_MOD_NAME_CTRL) {
            mask |= MODIFIER_CTRL;
        }
        if get_mod_state(XKB_MOD_NAME_SHIFT) {
            mask |= MODIFIER_SHIFT;
        }
        if get_mod_state(XKB_MOD_NAME_CAPS) {
            mask |= MODIFIER_CAPS;
        }
        if get_mod_state(XKB_MOD_NAME_MOD2) {
            mask |= MODIFIER_MOD2;
        }
        if get_mod_state(XKB_MOD_NAME_MOD3) {
            mask |= MODIFIER_MOD3;
        }
        if get_mod_state(XKB_MOD_NAME_MOD4) {
            mask |= MODIFIER_META;
        }
        if get_mod_state(XKB_MOD_NAME_MOD5) {
            mask |= MODIFIER_MOD5;
        }

        mask
    }

    /// Updates the modifiers from the depressed, latched and locked masks and the group.
    fn update_modifiers(&self, depressed: u32, latched: u32, locked: u32, group: u32) {
        let kb = self.keyboard_base();
        let Some(state) = kb.xkb_state.get() else {
            return;
        };

        xkb_state_update_mask(&state, depressed, latched, locked, 0, 0, group);

        if let Some(sym_state) = kb.xkb_sym_state.get() {
            xkb_state_update_mask(&sym_state, 0, 0, 0, 0, 0, group);
        }

        if !self.update_modifiers_state() {
            return;
        }

        let state = kb.modifiers_state.get();
        kb.keyboard_events.modifiers.emit(KeyboardModifiersEvent {
            depressed: state.depressed,
            latched: state.latched,
            locked: state.locked,
            group: state.group,
        });

        self.update_leds();
    }

    /// Updates the modifiers state; returns whether they changed.
    fn update_modifiers_state(&self) -> bool {
        let kb = self.keyboard_base();
        let Some(state) = kb.xkb_state.get() else {
            return false;
        };

        let depressed = xkb_state_serialize_mods(&state, XKB_STATE_MODS_DEPRESSED);
        let latched = xkb_state_serialize_mods(&state, XKB_STATE_MODS_LATCHED);
        let locked = xkb_state_serialize_mods(&state, XKB_STATE_MODS_LOCKED);
        let group = xkb_state_serialize_layout(&state, XKB_STATE_LAYOUT_EFFECTIVE);

        let current = kb.modifiers_state.get();
        if depressed == current.depressed
            && latched == current.latched
            && locked == current.locked
            && group == current.group
        {
            return false;
        }

        kb.modifiers_state.set(KeyboardModifiersState {
            depressed,
            latched,
            locked,
            group,
        });

        true
    }

    /// Updates the XKB state with a key press or release.
    fn update_xkb_state_with_key(&self, xkb_key: u32, pressed: bool) {
        let kb = self.keyboard_base();
        let state = kb
            .xkb_state
            .get()
            .expect("update_xkb_state_with_key: null state");
        xkb_state_update_key(
            &state,
            xkb_key,
            if pressed { XKB_KEY_DOWN } else { XKB_KEY_UP },
        );

        if self.update_modifiers_state() {
            let current = kb.modifiers_state.get();
            if let Some(sym_state) = kb.xkb_sym_state.get() {
                xkb_state_update_mask(&sym_state, 0, 0, 0, 0, 0, current.group);
            }

            kb.keyboard_events.modifiers.emit(KeyboardModifiersEvent {
                depressed: current.depressed,
                latched: current.latched,
                locked: current.locked,
                group: current.group,
            });
        }
    }

    fn update_keymap_fd(&self) {
        let kb = self.keyboard_base();
        log!(
            Debug,
            "Updating keymap fd for keyboard {}",
            self.hid_base().device_name.get()
        );

        if kb.xkb_keymap_fd.borrow().is_valid() {
            kb.xkb_keymap_fd.borrow_mut().reset();
        }

        if kb.xkb_keymap_v1_fd.borrow().is_valid() {
            kb.xkb_keymap_v1_fd.borrow_mut().reset();
        }

        let keymap = kb.xkb_keymap.get();
        let keymap = keymap.as_deref().expect("update_keymap_fd: null keymap");
        kb.xkb_keymap_string
            .set(xkb_keymap_get_as_string(keymap, XKB_KEYMAP_FORMAT_TEXT_V2).unwrap_or_default());
        kb.xkb_keymap_v1_string
            .set(xkb_keymap_get_as_string(keymap, XKB_KEYMAP_FORMAT_TEXT_V1).unwrap_or_default());

        let keymap_string = kb.xkb_keymap_string.get();
        let keymap_v1_string = kb.xkb_keymap_v1_string.get();

        let mut rw = FileDescriptor::new();
        let mut ro = FileDescriptor::new();
        let mut rw_v1 = FileDescriptor::new();
        let mut ro_v1 = FileDescriptor::new();
        if !crate::helpers::misc_functions::allocate_shm_file_pair(
            keymap_string.len() + 1,
            &mut rw,
            &mut ro,
        ) {
            log!(Err, "IKeyboard: failed to allocate shm pair for the keymap");
        } else if !crate::helpers::misc_functions::allocate_shm_file_pair(
            keymap_v1_string.len() + 1,
            &mut rw_v1,
            &mut ro_v1,
        ) {
            ro.reset();
            rw.reset();
            log!(Err, "IKeyboard: failed to allocate shm pair for keymap V1");
        } else {
            // both mappings are made, filled and unmapped by `write_keymap`.
            let keymap_ok = write_keymap(&rw, &keymap_string);
            let keymap_v1_ok = write_keymap(&rw_v1, &keymap_v1_string);
            rw.reset();
            rw_v1.reset();

            if !keymap_ok || !keymap_v1_ok {
                log!(Err, "IKeyboard: failed to mmap a shm pair for the keymap");
                ro.reset();
                ro_v1.reset();
            } else {
                kb.xkb_keymap_fd.set(ro);
                kb.xkb_keymap_v1_fd.set(ro_v1);

                {
                    let mut fd = kb.xkb_keymap_fd.borrow_mut();
                    let flags = fd.get_flags();
                    fd.set_flags(flags | libc::FD_CLOEXEC);
                }
                {
                    let mut fd = kb.xkb_keymap_v1_fd.borrow_mut();
                    let flags = fd.get_flags();
                    fd.set_flags(flags | libc::FD_CLOEXEC);
                }
            }
        }

        log!(
            Debug,
            "Updated keymap fd to {}, keymap V1 to: {}",
            kb.xkb_keymap_fd.borrow().get(),
            kb.xkb_keymap_v1_fd.borrow().get()
        );
    }

    fn get_pressed(&self, key: u32) -> bool {
        self.keyboard_base().pressed.any(|k| *k == key)
    }

    /// Whether the keyboard shares its states.
    fn share_states(&self) -> bool {
        self.keyboard_base().share_states.get()
    }

    /// Sets whether the states are shared, if the sharing is automatic.
    fn set_share_states_auto(&self, share_states: bool) {
        let kb = self.keyboard_base();
        if kb.share_states_auto.get() {
            kb.share_states.set(share_states);
        }
    }

    /// Records a key press or release in the pressed keys; returns whether
    /// the set of pressed keys changed.
    fn update_pressed(&self, key: u32, pressed: bool) -> bool {
        let contains = self.get_pressed(key);

        if contains && pressed {
            return false;
        }
        if !contains && !pressed {
            return false;
        }

        let kb = self.keyboard_base();
        if contains {
            kb.pressed.erase_if(|k| *k == key);
        } else {
            kb.pressed.push(key);
        }

        true
    }
}

/// Drops the xkb objects and the keymap descriptors.
fn i_keyboard_clear_manually_allocd(kb: &KeyboardBase) {
    let old = (
        kb.xkb_static_state.replace(None),
        kb.xkb_state.replace(None),
        kb.xkb_keymap.replace(None),
        kb.xkb_sym_state.replace(None),
    );
    drop(old);
    kb.xkb_keymap_fd.borrow_mut().reset();
    kb.xkb_keymap_v1_fd.borrow_mut().reset();
}

/// Emits `destroy` and releases the xkb objects and keymap
/// descriptors.
pub fn i_keyboard_destructor(this: &(impl IKeyboard + ?Sized)) {
    this.hid_base().events.destroy.emit(());

    i_keyboard_clear_manually_allocd(this.keyboard_base());
}

/// The capabilities of a keyboard.
pub fn i_keyboard_get_capabilities_base(_this: &(impl IKeyboard + ?Sized)) -> u32 {
    HidCapabilityType::Keyboard as u32
}

/// The HID type of a keyboard.
pub fn i_keyboard_get_type_base(_this: &(impl IKeyboard + ?Sized)) -> HidType {
    HidType::Keyboard
}

/// The string rule names.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StringRuleNames {
    pub layout: String,
    pub model: String,
    pub variant: String,
    pub options: String,
    pub rules: String,
}

/// The keyboard modifiers state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeyboardModifiersState {
    pub depressed: u32,
    pub latched: u32,
    pub locked: u32,
    pub group: u32,
}

/// The keyboard keymap event.
#[derive(Clone, Default)]
pub struct KeyboardKeymapEvent {
    pub keymap: Option<Rc<Keymap>>,
}

/// The keyboard events.
#[derive(Default)]
pub struct KeyboardEvents {
    pub key: SignalT<KeyboardKeyEvent>,
    pub modifiers: SignalT<KeyboardModifiersEvent>,
    pub keymap: SignalT<KeyboardKeymapEvent>,
    pub repeat_info: SignalT<()>,
}

/// The index XKB uses for an invalid modifier or LED.
pub const XKB_INVALID_INDEX: u32 = 0xffff_ffff;

/// The data members of `IKeyboard` (protocol-core added the first four; the
/// architect of fleet Desktop added the rest).
pub struct KeyboardBase {
    pub xkb_keymap_v1_string: Mut<String>,
    pub xkb_keymap_v1_fd: Mut<FileDescriptor>,
    pub repeat_rate: Mut<i32>,
    pub repeat_delay: Mut<i32>,
    pub keyboard_events: KeyboardEvents,
    pub active: Mut<bool>,
    pub enabled: Mut<bool>,
    pub allow_binds: Mut<bool>,
    /// Permission flag: whether this keyboard is allowed to be
    /// processed.
    pub allowed: Mut<bool>,
    /// If the keymap is overridden by the implementation,
    /// don't try to set keyboard rules anymore, to avoid overwriting the
    /// requested one.
    pub keymap_overridden: Mut<bool>,
    pub active_layout: Mut<u32>,
    pub xkb_state: Mut<Option<Rc<XkbState>>>,
    /// The XKB state for binds.
    pub xkb_static_state: Mut<Option<Rc<XkbState>>>,
    /// The XKB state that is the same as the static one but gets layouts.
    pub xkb_sym_state: Mut<Option<Rc<XkbState>>>,
    pub xkb_keymap: Mut<Option<Rc<Keymap>>>,
    pub modifiers_state: Mut<KeyboardModifiersState>,
    pub led_indexes: Mut<[u32; 3]>,
    pub mod_indexes: Mut<[u32; 8]>,
    pub leds: Mut<u32>,
    pub xkb_file_path: Mut<String>,
    pub xkb_keymap_string: Mut<String>,
    pub xkb_keymap_fd: Mut<FileDescriptor>,
    pub current_rules: Mut<StringRuleNames>,
    pub numlock_on: Mut<i32>,
    pub resolve_binds_by_sym: Mut<bool>,
    pub self_: Mut<Wp<dyn IKeyboard>>,
    pub(crate) pressed: Mut<Vec<u32>>,
    pub(crate) share_states: Mut<bool>,
    pub(crate) share_states_auto: Mut<bool>,
}

impl Default for KeyboardBase {
    fn default() -> Self {
        KeyboardBase {
            xkb_keymap_v1_string: Mut::new(String::new()),
            xkb_keymap_v1_fd: Mut::new(FileDescriptor::new()),
            repeat_rate: Mut::new(0),
            repeat_delay: Mut::new(0),
            keyboard_events: KeyboardEvents::default(),
            active: Mut::new(false),
            enabled: Mut::new(true),
            allow_binds: Mut::new(true),
            allowed: Mut::new(true),
            keymap_overridden: Mut::new(false),
            active_layout: Mut::new(0),
            xkb_state: Mut::new(None),
            xkb_static_state: Mut::new(None),
            xkb_sym_state: Mut::new(None),
            xkb_keymap: Mut::new(None),
            modifiers_state: Mut::new(KeyboardModifiersState::default()),
            // only the first element is invalid; the others are 0.
            led_indexes: Mut::new([XKB_INVALID_INDEX, 0, 0]),
            mod_indexes: Mut::new([XKB_INVALID_INDEX, 0, 0, 0, 0, 0, 0, 0]),
            leds: Mut::new(0),
            xkb_file_path: Mut::new(String::new()),
            xkb_keymap_string: Mut::new(String::new()),
            xkb_keymap_fd: Mut::new(FileDescriptor::new()),
            current_rules: Mut::new(StringRuleNames::default()),
            numlock_on: Mut::new(-1),
            resolve_binds_by_sym: Mut::new(false),
            self_: Mut::new(Wp::default()),
            pressed: Mut::new(Vec::new()),
            share_states: Mut::new(true),
            share_states_auto: Mut::new(true),
        }
    }
}

/// The keyboard key event.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KeyboardKeyEvent {
    pub time_ms: u32,
    pub keycode: u32,
    pub update_mods: bool,
    pub state: wayland::WlKeyboardKeyState,
}

impl Default for KeyboardKeyEvent {
    fn default() -> Self {
        KeyboardKeyEvent {
            time_ms: 0,
            keycode: 0,
            update_mods: false,
            state: wayland::WlKeyboardKeyState::PRESSED,
        }
    }
}

/// The keyboard modifiers event.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeyboardModifiersEvent {
    pub depressed: u32,
    pub latched: u32,
    pub locked: u32,
    pub group: u32,
}
