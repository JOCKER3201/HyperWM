// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit views; docs/DESKTOP.md.

use hyperwm_utils::memory::{Sp, dynamic_pointer_cast};
use hyperwm_utils::upcast;

use crate::desktop::desktop_types::{ViewSp, WorkspaceSp};
use crate::desktop::state::layer_state::layer_state;
use crate::desktop::state::other_view_state::other_view_state;
use crate::desktop::state::window_state::window_state;
use crate::desktop::view::focusable::focusable::IFocusable;
use crate::desktop::view::popup::Popup;
use crate::desktop::view::session_lock::SessionLock;
use crate::desktop::view::surface_tree::popup_owner::IPopupOwner;
use crate::desktop::view::types::alpha_modifiable::IAlphaModifiable;
use crate::desktop::view::view::{IView, ViewType};
use crate::desktop::view::wl_surface::WlSurface;

/// The views for workspace.
pub fn get_views_for_workspace(ws: WorkspaceSp) -> Vec<ViewSp> {
    let mut views: Vec<ViewSp> = Vec::new();

    if !ws.valid() {
        return views;
    }

    for w in window_state().windows() {
        if !IView::mapped(&*w)
            || !IFocusable::accepts_input(&*w)
            || !IAlphaModifiable::alpha_non_zero(&*w)
            || !IView::resource(&*w).valid()
            || w.workspace.get() != ws
        {
            continue;
        }

        views.push(upcast!(w.clone(), dyn IView));

        IView::wl_surface(&*w)
            .resource()
            .breadthfirst(&mut |s, _pos| {
                let surf = WlSurface::from_resource(s.clone());
                if !surf.valid() || !s.mapped.get() {
                    return;
                }

                let view = surf.view();
                if !view.valid() || !view.mapped() || !view.accepts_input() {
                    return;
                }

                let alpha_modifier = dynamic_pointer_cast::<dyn IAlphaModifiable, _>(&view);
                if alpha_modifier.valid() && !alpha_modifier.alpha_non_zero() {
                    return;
                }

                views.push(view);
            });

        // xwl windows dont have this
        let head = w.popup_head();
        if head.valid() {
            head.breadthfirst(&mut |s: Sp<Popup>| {
                let surf = s.wl_surface();
                if !surf.valid()
                    || !surf.resource().valid()
                    || !s.mapped()
                    || !s.accepts_input()
                    || !s.alpha_non_zero()
                {
                    return;
                }

                views.push(surf.view());
            });
        }
    }

    for l in layer_state().layers() {
        if !l.mapped()
            || !l.accepts_input()
            || !l.alpha_non_zero()
            || l.monitor.get() != ws.monitor.get()
        {
            continue;
        }

        views.push(upcast!(l.clone(), dyn IView));

        l.popup_head().breadthfirst(&mut |p: Sp<Popup>| {
            let surf = p.wl_surface();
            if !surf.valid()
                || !surf.resource().valid()
                || !p.mapped()
                || !p.accepts_input()
                || !p.alpha_non_zero()
            {
                return;
            }

            views.push(surf.view());
        });
    }

    for vr in other_view_state().views() {
        let v = vr.lock();

        if !v.valid() {
            continue;
        }

        if !v.mapped() || !v.accepts_input() || !v.resource().valid() || !v.desktop_component() {
            continue;
        }

        let alpha_modifier = dynamic_pointer_cast::<dyn IAlphaModifiable, _>(&v);
        if alpha_modifier.valid() && !alpha_modifier.alpha_non_zero() {
            continue;
        }

        if v.type_() == ViewType::LockScreen {
            let lock = SessionLock::from_view(v);
            if lock.monitor() != ws.monitor.get() {
                continue;
            }

            views.push(upcast!(lock, dyn IView));
            continue;
        }
    }

    views
}
