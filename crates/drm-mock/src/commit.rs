// HyperWM (mock-drm): atomic commits as
// the uapi documents them (include/uapi/drm/drm_mode.h: DRM_MODE_ATOMIC_*,
// DRM_MODE_PAGE_FLIP_*; the kernel's KMS documentation of atomic mode
// setting, properties and their checks), and the legacy SETCRTC, PAGE_FLIP,
// SETPLANE and SETPROPERTY requests expressed as atomic state changes, as
// atomic drivers implement them. No kernel code is translated.

//! Staged state, validation and application of commits.

use std::collections::BTreeSet;
use std::os::fd::IntoRawFd;

use hyperwm_drm::*;
use rustix::io::Errno;

use crate::config::MockPlaneType;
use crate::inner::File;
use crate::inner::{Inner, Obj, PendingEvent, Props, mode_valid, pget, pset};
use crate::props::{PropKind, ROTATE_MASK};
use crate::sync::{self, FenceId};
use crate::user::write_array;

/// A copy of the mode object state a commit edits.
pub(crate) struct Staged {
    pub crtcs: Vec<Props>,
    pub planes: Vec<Props>,
    pub connectors: Vec<Props>,
    pub crtcs_in: BTreeSet<usize>,
    pub planes_in: BTreeSet<usize>,
    pub connectors_in: BTreeSet<usize>,
    pub in_fences: Vec<(usize, FenceId)>,
    /// (CRTC index, user pointer) of each `OUT_FENCE_PTR`.
    pub out_fences: Vec<(usize, u64)>,
}

/// How a commit is applied.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct CommitOpts {
    pub test_only: bool,
    pub nonblock: bool,
    pub allow_modeset: bool,
    pub event: bool,
    pub async_flip: bool,
    pub user_data: u64,
}

impl CommitOpts {
    pub fn from_atomic_flags(flags: u32, user_data: u64) -> CommitOpts {
        CommitOpts {
            test_only: flags & DRM_MODE_ATOMIC_TEST_ONLY != 0,
            nonblock: flags & DRM_MODE_ATOMIC_NONBLOCK != 0,
            allow_modeset: flags & DRM_MODE_ATOMIC_ALLOW_MODESET != 0,
            event: flags & DRM_MODE_PAGE_FLIP_EVENT != 0,
            async_flip: flags & DRM_MODE_PAGE_FLIP_ASYNC != 0,
            user_data,
        }
    }

    /// A legacy request: blocking, may modeset, no event.
    pub fn legacy() -> CommitOpts {
        CommitOpts {
            allow_modeset: true,
            ..CommitOpts::default()
        }
    }
}

/// Writes `-1` to every out-fence pointer (a failed or test-only commit).
fn clear_out_fences(st: &Staged) {
    for (_, ptr) in &st.out_fences {
        // SAFETY: the pointer came with the request (`OUT_FENCE_PTR`), which
        // the caller guarantees to be a writable `s32`.
        let _ = unsafe { write_array::<i32>(*ptr, &[-1]) };
    }
}

impl Inner {
    pub fn stage(&self) -> Staged {
        Staged {
            crtcs: self.crtcs.iter().map(|c| c.props.clone()).collect(),
            planes: self.planes.iter().map(|p| p.props.clone()).collect(),
            connectors: self.connectors.iter().map(|c| c.props.clone()).collect(),
            crtcs_in: BTreeSet::new(),
            planes_in: BTreeSet::new(),
            connectors_in: BTreeSet::new(),
            in_fences: Vec::new(),
            out_fences: Vec::new(),
        }
    }

    /// Whether `value` names an existing object of the property's object type
    /// or an existing blob (0 always does).
    fn reference_valid(&self, kind: &PropKind, value: u64) -> bool {
        if value == 0 {
            return true;
        }
        match kind {
            PropKind::Blob => self.blobs.contains_key(&(value as u32)),
            PropKind::Object(type_) => {
                value <= u32::MAX as u64
                    && self
                        .object(value as u32)
                        .is_some_and(|o| o.type_() == *type_)
            }
            _ => true,
        }
    }

    /// Sets one property in the staged state, with the checks of atomic
    /// property setting.
    pub fn stage_prop(
        &self,
        file: &File,
        st: &mut Staged,
        obj_id: u32,
        prop_id: u32,
        value: u64,
        opts: &CommitOpts,
    ) -> Result<(), Errno> {
        let obj = self.object(obj_id).ok_or(Errno::NOENT)?;
        if !matches!(obj, Obj::Crtc(_) | Obj::Plane(_) | Obj::Connector(_)) {
            return Err(Errno::INVAL);
        }
        if !self.holds(file, obj) {
            return Err(Errno::NOENT);
        }
        let props = match obj {
            Obj::Crtc(i) => &st.crtcs[i],
            Obj::Plane(i) => &st.planes[i],
            Obj::Connector(i) => &st.connectors[i],
            _ => unreachable!("checked above"),
        };
        let current = pget(props, prop_id).ok_or(Errno::NOENT)?;
        let def = self.props.get(&prop_id).ok_or(Errno::NOENT)?;
        if def.immutable || prop_id == self.p.dpms {
            return Err(Errno::INVAL);
        }
        if !def.value_in_range(value) || !self.reference_valid(&def.kind, value) {
            return Err(Errno::INVAL);
        }
        let p = &self.p;
        // A lessee may only point at the CRTCs it holds.
        if prop_id == p.crtc_id
            && value != 0
            && let Some(ci) = self.crtc_index(value as u32)
            && !self.holds(file, Obj::Crtc(ci))
        {
            return Err(Errno::ACCESS);
        }
        let blob_len = |v: u64| {
            self.blobs
                .get(&(v as u32))
                .map(|b| b.data.len())
                .unwrap_or(0)
        };
        let mut stored = value;
        if prop_id == p.mode_id && value != 0 {
            let mode = self.blob_mode(value);
            if blob_len(value) != std::mem::size_of::<DrmModeModeInfo>()
                || !mode.is_some_and(|m| mode_valid(&m))
            {
                return Err(Errno::INVAL);
            }
        }
        if (prop_id == p.gamma_lut || prop_id == p.degamma_lut)
            && value != 0
            && blob_len(value) % std::mem::size_of::<DrmColorLut>() != 0
        {
            return Err(Errno::INVAL);
        }
        if prop_id == p.ctm && value != 0 && blob_len(value) != std::mem::size_of::<DrmColorCtm>() {
            return Err(Errno::INVAL);
        }
        if prop_id == p.hdr_output_metadata
            && value != 0
            && blob_len(value) != std::mem::size_of::<HdrOutputMetadata>()
        {
            return Err(Errno::INVAL);
        }
        if prop_id == p.fb_damage_clips
            && value != 0
            && blob_len(value) % std::mem::size_of::<DrmModeRect>() != 0
        {
            return Err(Errno::INVAL);
        }
        if let Obj::Plane(pi) = obj
            && prop_id == self.planes[pi].rotation
            && !(value & ROTATE_MASK).is_power_of_two()
        {
            return Err(Errno::INVAL);
        }
        if prop_id == p.link_status && current == DRM_MODE_LINK_STATUS_GOOD as u64 {
            // Userspace never downgrades a good link; only the hardware does.
            stored = current;
        }
        if prop_id == p.out_fence_ptr {
            stored = 0;
        }
        if prop_id == p.in_fence_fd {
            stored = -1i64 as u64;
        }
        let changes = stored != current || (prop_id == p.in_fence_fd && value as i64 != -1);
        if opts.async_flip && changes {
            let allowed =
                prop_id == p.fb_id || prop_id == p.fb_damage_clips || prop_id == p.in_fence_fd;
            let primary = matches!(obj, Obj::Plane(i) if self.planes[i].config.type_ == MockPlaneType::Primary);
            if !allowed || !primary {
                return Err(Errno::INVAL);
            }
        }
        match obj {
            Obj::Crtc(i) => {
                if prop_id == p.out_fence_ptr && value != 0 {
                    st.out_fences.push((i, value));
                }
                pset(&mut st.crtcs[i], prop_id, stored);
                st.crtcs_in.insert(i);
            }
            Obj::Plane(i) => {
                if prop_id == p.in_fence_fd && value as i64 != -1 {
                    if st.in_fences.iter().any(|(pl, _)| *pl == i) {
                        return Err(Errno::INVAL);
                    }
                    let fd = value as i64 as i32;
                    // SAFETY: the value is an fd of this process that the
                    // caller keeps open for the duration of the ioctl.
                    let borrowed = unsafe { std::os::fd::BorrowedFd::borrow_raw(fd) };
                    let fence = sync::import_sync_file(borrowed).map_err(|_| Errno::INVAL)?;
                    st.in_fences.push((i, fence));
                }
                pset(&mut st.planes[i], prop_id, stored);
                st.planes_in.insert(i);
            }
            Obj::Connector(i) => {
                pset(&mut st.connectors[i], prop_id, stored);
                st.connectors_in.insert(i);
            }
            _ => unreachable!("checked above"),
        }
        Ok(())
    }

    /// Whether `plane` can scan out framebuffer `fb_id`.
    fn plane_takes_fb(&self, plane: usize, fb_id: u32) -> bool {
        let Some(fb) = self.fbs.get(&fb_id) else {
            return false;
        };
        let formats = &self.planes[plane].config.formats;
        formats.iter().any(|(format, modifiers)| {
            *format == fb.format
                && (fb.modifier == DRM_FORMAT_MOD_INVALID
                    || modifiers.contains(&fb.modifier)
                    || (modifiers.is_empty() && fb.modifier == DRM_FORMAT_MOD_LINEAR))
        })
    }

    /// Checks the staged state as the kernel's atomic check does and, unless
    /// testing, applies it.
    pub fn check_and_commit(
        &mut self,
        file_id: u64,
        mut st: Staged,
        opts: &CommitOpts,
    ) -> Result<(), Errno> {
        let result = self.check(&mut st, opts);
        if let Err(e) = result {
            clear_out_fences(&st);
            return Err(e);
        }
        if opts.test_only {
            clear_out_fences(&st);
            return Ok(());
        }
        if opts.nonblock && st.crtcs_in.iter().any(|ci| self.crtcs[*ci].busy) {
            clear_out_fences(&st);
            return Err(Errno::BUSY);
        }
        self.apply(file_id, st, opts)
    }

    fn check(&self, st: &mut Staged, opts: &CommitOpts) -> Result<(), Errno> {
        let p = self.p.clone();
        let crtc_of = |props: &Props| pget(props, p.crtc_id).unwrap_or(0) as u32;
        // Planes and connectors pull their old and new CRTC into the state.
        for &pi in &st.planes_in.clone() {
            for id in [crtc_of(&self.planes[pi].props), crtc_of(&st.planes[pi])] {
                if let Some(ci) = self.crtc_index(id) {
                    st.crtcs_in.insert(ci);
                }
            }
        }
        for &ci in &st.connectors_in.clone() {
            for id in [
                crtc_of(&self.connectors[ci].props),
                crtc_of(&st.connectors[ci]),
            ] {
                if let Some(c) = self.crtc_index(id) {
                    st.crtcs_in.insert(c);
                }
            }
        }
        if opts.event && st.crtcs_in.is_empty() {
            return Err(Errno::INVAL);
        }

        for &ci in &st.crtcs_in {
            let crtc_id = self.crtcs[ci].id;
            let new = &st.crtcs[ci];
            let old = &self.crtcs[ci].props;
            let enable = pget(new, p.mode_id).unwrap_or(0) != 0;
            let active = pget(new, p.active) == Some(1);
            let old_active = pget(old, p.active) == Some(1);
            if active && !enable {
                return Err(Errno::INVAL);
            }
            let routed = st
                .connectors
                .iter()
                .filter(|c| crtc_of(c) == crtc_id)
                .count();
            if enable != (routed > 0) || routed > 1 {
                return Err(Errno::INVAL);
            }
            let mode_changed = pget(new, p.mode_id) != pget(old, p.mode_id);
            let active_changed = active != old_active;
            let connectors_changed = self.connectors.iter().enumerate().any(|(i, c)| {
                let (was, is) = (
                    crtc_of(&c.props) == crtc_id,
                    crtc_of(&st.connectors[i]) == crtc_id,
                );
                was != is
                    || (is
                        && (pget(&c.props, c.max_bpc) != pget(&st.connectors[i], c.max_bpc)
                            || pget(&c.props, c.colorspace)
                                != pget(&st.connectors[i], c.colorspace)))
            });
            let needs_modeset = mode_changed || active_changed || connectors_changed;
            if needs_modeset && (!opts.allow_modeset || opts.async_flip) {
                return Err(Errno::INVAL);
            }
            for (lut, size) in [
                (p.gamma_lut, p.gamma_lut_size),
                (p.degamma_lut, p.degamma_lut_size),
            ] {
                if let Some(blob) = pget(new, lut).filter(|b| *b != 0) {
                    let len = self
                        .blobs
                        .get(&(blob as u32))
                        .map(|b| b.data.len())
                        .unwrap_or(0);
                    if (len / std::mem::size_of::<DrmColorLut>()) as u64
                        != pget(new, size).unwrap_or(0)
                    {
                        return Err(Errno::INVAL);
                    }
                }
            }
            if opts.event && !active && !old_active {
                return Err(Errno::INVAL);
            }
        }

        for &ci in &st.connectors_in {
            let crtc = crtc_of(&st.connectors[ci]);
            if crtc != 0 {
                let index = self.crtc_index(crtc).ok_or(Errno::INVAL)?;
                if self.encoders[self.connectors[ci].encoder].possible_crtcs & (1 << index) == 0 {
                    return Err(Errno::INVAL);
                }
            }
        }

        let mut planes: BTreeSet<usize> = st.planes_in.clone();
        for (i, props) in st.planes.iter().enumerate() {
            if let Some(ci) = self.crtc_index(crtc_of(props))
                && st.crtcs_in.contains(&ci)
            {
                planes.insert(i);
            }
        }
        for pi in planes {
            let props = &st.planes[pi];
            let fb_id = pget(props, p.fb_id).unwrap_or(0) as u32;
            let crtc = crtc_of(props);
            if (fb_id == 0) != (crtc == 0) {
                return Err(Errno::INVAL);
            }
            if fb_id == 0 {
                continue;
            }
            let plane = &self.planes[pi];
            let ci = self.crtc_index(crtc).ok_or(Errno::INVAL)?;
            if plane.config.possible_crtcs & (1 << ci) == 0 {
                return Err(Errno::INVAL);
            }
            if pget(&st.crtcs[ci], p.mode_id).unwrap_or(0) == 0 {
                return Err(Errno::INVAL);
            }
            if !self.plane_takes_fb(pi, fb_id) {
                return Err(Errno::INVAL);
            }
            let fb = &self.fbs[&fb_id];
            let g = |id: u32| pget(props, id).unwrap_or(0);
            let (src_x, src_y, src_w, src_h) = (g(p.src_x), g(p.src_y), g(p.src_w), g(p.src_h));
            let (fb_w, fb_h) = ((fb.width as u64) << 16, (fb.height as u64) << 16);
            if src_w > fb_w || src_x > fb_w - src_w || src_h > fb_h || src_y > fb_h - src_h {
                return Err(Errno::NOSPC);
            }
            let (crtc_x, crtc_y) = (g(p.crtc_x) as i64, g(p.crtc_y) as i64);
            let (crtc_w, crtc_h) = (g(p.crtc_w) as i64, g(p.crtc_h) as i64);
            if crtc_x + crtc_w > i32::MAX as i64 || crtc_y + crtc_h > i32::MAX as i64 {
                return Err(Errno::RANGE);
            }
            // Damage clips are rectangles inside the framebuffer; the kernel bounds them by the
            // framebuffer size in 16.16 units, as it does the source rectangle.
            let clips = self
                .blob_data(pget(props, p.fb_damage_clips))
                .map(|d| crate::inner::array_from_bytes::<DrmModeRect>(&d));
            for clip in clips.unwrap_or_default() {
                if clip.x1 >= clip.x2
                    || clip.y1 >= clip.y2
                    || clip.x1 < 0
                    || clip.y1 < 0
                    || clip.x2 as u64 > fb_w
                    || clip.y2 as u64 > fb_h
                {
                    return Err(Errno::INVAL);
                }
            }
            // A plane cannot move from one CRTC to another in one commit; it has to be disabled first.
            let old_crtc = crtc_of(&self.planes[pi].props);
            if old_crtc != 0 && old_crtc != crtc {
                return Err(Errno::INVAL);
            }
            if plane.config.type_ == MockPlaneType::Cursor {
                let caps = &self.config.caps;
                if crtc_w as u64 > caps.cursor_width || crtc_h as u64 > caps.cursor_height {
                    return Err(Errno::INVAL);
                }
                if src_w != (crtc_w as u64) << 16 || src_h != (crtc_h as u64) << 16 {
                    return Err(Errno::INVAL);
                }
            }
            if !plane.config.can_position {
                // No scaling: the source rectangle has the size of the destination.
                if src_w != (crtc_w as u64) << 16 || src_h != (crtc_h as u64) << 16 {
                    return Err(Errno::RANGE);
                }
                // A visible plane, clipped to the mode, must cover the whole mode.
                let mode = self
                    .blob_mode(pget(&st.crtcs[ci], p.mode_id).unwrap_or(0))
                    .ok_or(Errno::INVAL)?;
                let (mode_w, mode_h) = (mode.hdisplay as i64, mode.vdisplay as i64);
                let (x1, y1) = (crtc_x.max(0), crtc_y.max(0));
                let (x2, y2) = ((crtc_x + crtc_w).min(mode_w), (crtc_y + crtc_h).min(mode_h));
                let visible = x1 < x2 && y1 < y2;
                if visible && (x1, y1, x2, y2) != (0, 0, mode_w, mode_h) {
                    return Err(Errno::INVAL);
                }
            }
        }
        Ok(())
    }

    fn apply(&mut self, file_id: u64, st: Staged, opts: &CommitOpts) -> Result<(), Errno> {
        // Out-fences are created and written before the state changes, so a
        // bad pointer fails the commit cleanly.
        let mut out = Vec::new();
        for (ci, ptr) in &st.out_fences {
            let fence = sync::new_fence(false);
            let fd = match sync::export_sync_file(fence) {
                Ok(fd) => fd,
                Err(e) => {
                    clear_out_fences(&st);
                    return Err(e);
                }
            };
            let raw = fd.into_raw_fd();
            // SAFETY: `OUT_FENCE_PTR` points to a writable `s32`.
            if let Err(e) = unsafe { write_array::<i32>(*ptr, &[raw]) } {
                // SAFETY: `raw` was just released from an `OwnedFd`.
                drop(unsafe { <std::os::fd::OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(raw) });
                clear_out_fences(&st);
                return Err(e);
            }
            out.push((*ci, fence));
        }
        for (i, props) in st.crtcs.into_iter().enumerate() {
            self.crtcs[i].props = props;
        }
        for (i, props) in st.planes.into_iter().enumerate() {
            self.planes[i].props = props;
        }
        for (i, props) in st.connectors.into_iter().enumerate() {
            self.connectors[i].props = props;
        }
        for &pi in &st.planes_in {
            self.planes[pi].in_fence = st
                .in_fences
                .iter()
                .find(|(pl, _)| *pl == pi)
                .map(|(_, f)| *f);
        }
        for (ci, fence) in out {
            self.crtcs[ci].out_fences.push(fence);
        }
        for &ci in &st.crtcs_in {
            if opts.event {
                self.crtcs[ci].events.push(PendingEvent {
                    file: file_id,
                    user_data: opts.user_data,
                });
            }
            if opts.nonblock {
                self.crtcs[ci].busy = true;
            }
        }
        self.collect_garbage();
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Legacy requests
    // -----------------------------------------------------------------------

    /// `DRM_IOCTL_MODE_SETCRTC`.
    pub fn legacy_setcrtc(
        &mut self,
        file_index: usize,
        req: &DrmModeCrtc,
        connectors: &[u32],
    ) -> Result<(), Errno> {
        let file_id = self.files[file_index].id;
        let p = self.p.clone();
        let ci = self.crtc_index(req.crtc_id).ok_or(Errno::NOENT)?;
        if !self.holds(&self.files[file_index], Obj::Crtc(ci)) {
            return Err(Errno::NOENT);
        }
        let crtc_id = req.crtc_id;
        let mode = (req.mode_valid != 0).then_some(req.mode);
        if let Some(m) = &mode
            && !mode_valid(m)
        {
            return Err(Errno::INVAL);
        }
        let fb_id = match (mode, req.fb_id) {
            (Some(_), u32::MAX) => {
                // -1: keep the current framebuffer.
                let primary = self.crtcs[ci].primary.ok_or(Errno::INVAL)?;
                pget(&self.planes[primary].props, p.fb_id).unwrap_or(0) as u32
            }
            (Some(_), 0) => return Err(Errno::INVAL),
            (Some(_), id) => {
                if !self.fbs.contains_key(&id) {
                    return Err(Errno::NOENT);
                }
                id
            }
            (None, _) => 0,
        };
        if connectors.is_empty() && mode.is_some() {
            return Err(Errno::INVAL);
        }
        if !connectors.is_empty() && (mode.is_none() || fb_id == 0) {
            return Err(Errno::INVAL);
        }
        let mut conn_indices = Vec::new();
        for id in connectors {
            match self.object(*id) {
                Some(Obj::Connector(i))
                    if self.holds(&self.files[file_index], Obj::Connector(i)) =>
                {
                    conn_indices.push(i)
                }
                _ => return Err(Errno::NOENT),
            }
        }
        let mut st = self.stage();
        st.crtcs_in.insert(ci);
        let primary = self.crtcs[ci].primary;
        match mode {
            Some(m) => {
                let fb = self.fbs.get(&fb_id).ok_or(Errno::NOENT)?;
                let (w, h) = (m.hdisplay as u32, m.vdisplay as u32);
                if req.x.checked_add(w).is_none_or(|r| r > fb.width)
                    || req.y.checked_add(h).is_none_or(|b| b > fb.height)
                {
                    return Err(Errno::NOSPC);
                }
                let blob = self.add_blob(struct_bytes(&m).to_vec(), None);
                pset(&mut st.crtcs[ci], p.mode_id, blob as u64);
                pset(&mut st.crtcs[ci], p.active, 1);
                if let Some(pi) = primary {
                    let props = &mut st.planes[pi];
                    for (prop, v) in [
                        (p.fb_id, fb_id as u64),
                        (p.crtc_id, crtc_id as u64),
                        (p.src_x, (req.x as u64) << 16),
                        (p.src_y, (req.y as u64) << 16),
                        (p.src_w, (w as u64) << 16),
                        (p.src_h, (h as u64) << 16),
                        (p.crtc_x, 0),
                        (p.crtc_y, 0),
                        (p.crtc_w, w as u64),
                        (p.crtc_h, h as u64),
                    ] {
                        pset(props, prop, v);
                    }
                    st.planes_in.insert(pi);
                }
                // Connectors move to this CRTC; CRTCs left without one turn off.
                for (i, c) in st.connectors.iter_mut().enumerate() {
                    let on = pget(c, p.crtc_id).unwrap_or(0) as u32;
                    if conn_indices.contains(&i) {
                        if on != crtc_id
                            && let Some(old) = self.crtc_index(on)
                        {
                            st.crtcs_in.insert(old);
                        }
                        pset(c, p.crtc_id, crtc_id as u64);
                        st.connectors_in.insert(i);
                    } else if on == crtc_id {
                        pset(c, p.crtc_id, 0);
                        st.connectors_in.insert(i);
                    }
                }
                for other in 0..self.crtcs.len() {
                    if other == ci {
                        continue;
                    }
                    let other_id = self.crtcs[other].id;
                    let has = st
                        .connectors
                        .iter()
                        .any(|c| pget(c, p.crtc_id) == Some(other_id as u64));
                    if !has && pget(&st.crtcs[other], p.mode_id).unwrap_or(0) != 0 {
                        pset(&mut st.crtcs[other], p.mode_id, 0);
                        pset(&mut st.crtcs[other], p.active, 0);
                        st.crtcs_in.insert(other);
                        for (pi, pl) in st.planes.iter_mut().enumerate() {
                            if pget(pl, p.crtc_id) == Some(other_id as u64) {
                                pset(pl, p.crtc_id, 0);
                                pset(pl, p.fb_id, 0);
                                st.planes_in.insert(pi);
                            }
                        }
                    }
                }
            }
            None => {
                pset(&mut st.crtcs[ci], p.mode_id, 0);
                pset(&mut st.crtcs[ci], p.active, 0);
                for (pi, pl) in st.planes.iter_mut().enumerate() {
                    if pget(pl, p.crtc_id) == Some(crtc_id as u64) {
                        pset(pl, p.crtc_id, 0);
                        pset(pl, p.fb_id, 0);
                        st.planes_in.insert(pi);
                    }
                }
                for (i, c) in st.connectors.iter_mut().enumerate() {
                    if pget(c, p.crtc_id) == Some(crtc_id as u64) {
                        pset(c, p.crtc_id, 0);
                        st.connectors_in.insert(i);
                    }
                }
            }
        }
        let result = self.check_and_commit(file_id, st, &CommitOpts::legacy());
        self.collect_garbage();
        result
    }

    /// `DRM_IOCTL_MODE_PAGE_FLIP` (with or without a target vblank).
    pub fn legacy_page_flip(
        &mut self,
        file_index: usize,
        crtc_id: u32,
        fb_id: u32,
        flags: u32,
        user_data: u64,
    ) -> Result<(), Errno> {
        let file_id = self.files[file_index].id;
        let p = self.p.clone();
        let ci = self.crtc_index(crtc_id).ok_or(Errno::NOENT)?;
        if !self.holds(&self.files[file_index], Obj::Crtc(ci)) {
            return Err(Errno::NOENT);
        }
        let new_fb = self.fbs.get(&fb_id).ok_or(Errno::NOENT)?;
        if pget(&self.crtcs[ci].props, p.active) != Some(1)
            || pget(&self.crtcs[ci].props, p.mode_id).unwrap_or(0) == 0
        {
            return Err(Errno::INVAL);
        }
        let primary = self.crtcs[ci].primary.ok_or(Errno::INVAL)?;
        let current = pget(&self.planes[primary].props, p.fb_id).unwrap_or(0) as u32;
        let Some(current_fb) = self.fbs.get(&current) else {
            // The framebuffer went away (a hotplug userspace has not seen yet).
            return Err(Errno::BUSY);
        };
        if current_fb.format != new_fb.format {
            return Err(Errno::INVAL);
        }
        if self.crtcs[ci].busy {
            return Err(Errno::BUSY);
        }
        let mut st = self.stage();
        pset(&mut st.planes[primary], p.fb_id, fb_id as u64);
        st.planes_in.insert(primary);
        st.crtcs_in.insert(ci);
        let opts = CommitOpts {
            nonblock: true,
            event: flags & DRM_MODE_PAGE_FLIP_EVENT != 0,
            user_data,
            ..CommitOpts::default()
        };
        self.check_and_commit(file_id, st, &opts)
    }

    /// `DRM_IOCTL_MODE_SETPLANE`.
    pub fn legacy_setplane(
        &mut self,
        file_index: usize,
        req: &DrmModeSetPlane,
    ) -> Result<(), Errno> {
        let file_id = self.files[file_index].id;
        let p = self.p.clone();
        let pi = match self.object(req.plane_id) {
            Some(Obj::Plane(i)) if self.holds(&self.files[file_index], Obj::Plane(i)) => i,
            _ => return Err(Errno::NOENT),
        };
        let mut st = self.stage();
        st.planes_in.insert(pi);
        if req.fb_id == 0 {
            pset(&mut st.planes[pi], p.fb_id, 0);
            pset(&mut st.planes[pi], p.crtc_id, 0);
            return self.check_and_commit(file_id, st, &CommitOpts::legacy());
        }
        let ci = self.crtc_index(req.crtc_id).ok_or(Errno::NOENT)?;
        if !self.holds(&self.files[file_index], Obj::Crtc(ci)) {
            return Err(Errno::NOENT);
        }
        if !self.fbs.contains_key(&req.fb_id) {
            return Err(Errno::NOENT);
        }
        for (prop, v) in [
            (p.fb_id, req.fb_id as u64),
            (p.crtc_id, req.crtc_id as u64),
            (p.crtc_x, req.crtc_x as i64 as u64),
            (p.crtc_y, req.crtc_y as i64 as u64),
            (p.crtc_w, req.crtc_w as u64),
            (p.crtc_h, req.crtc_h as u64),
            (p.src_x, req.src_x as u64),
            (p.src_y, req.src_y as u64),
            (p.src_w, req.src_w as u64),
            (p.src_h, req.src_h as u64),
        ] {
            pset(&mut st.planes[pi], prop, v);
        }
        if (req.crtc_w as u64) > i32::MAX as u64 || (req.crtc_h as u64) > i32::MAX as u64 {
            return Err(Errno::RANGE);
        }
        self.check_and_commit(file_id, st, &CommitOpts::legacy())
    }

    /// `DRM_IOCTL_MODE_SETPROPERTY` / `DRM_IOCTL_MODE_OBJ_SETPROPERTY`: a
    /// blocking one-property commit (DPMS switches the routed CRTC).
    pub fn legacy_set_property(
        &mut self,
        file_index: usize,
        obj_id: u32,
        obj_type: u32,
        prop_id: u32,
        value: u64,
    ) -> Result<(), Errno> {
        let file_id = self.files[file_index].id;
        let p = self.p.clone();
        let obj = self.object(obj_id).ok_or(Errno::NOENT)?;
        if obj_type != DRM_MODE_OBJECT_ANY && obj.type_() != obj_type {
            return Err(Errno::NOENT);
        }
        if !self.holds(&self.files[file_index], obj) {
            return Err(Errno::NOENT);
        }
        let props = self.obj_props(obj).ok_or(Errno::INVAL)?;
        if pget(props, prop_id).is_none() {
            return Err(Errno::INVAL);
        }
        let mut st = self.stage();
        if prop_id == p.dpms {
            let Obj::Connector(i) = obj else {
                return Err(Errno::INVAL);
            };
            let def = &self.props[&prop_id];
            if !def.value_in_range(value) {
                return Err(Errno::INVAL);
            }
            pset(&mut st.connectors[i], p.dpms, value);
            st.connectors_in.insert(i);
            let crtc = pget(&st.connectors[i], p.crtc_id).unwrap_or(0) as u32;
            if let Some(ci) = self.crtc_index(crtc) {
                pset(
                    &mut st.crtcs[ci],
                    p.active,
                    u64::from(value == DRM_MODE_DPMS_ON as u64),
                );
                st.crtcs_in.insert(ci);
            }
            return self.check_and_commit(file_id, st, &CommitOpts::legacy());
        }
        let opts = CommitOpts::legacy();
        self.stage_prop(
            &self.files[file_index],
            &mut st,
            obj_id,
            prop_id,
            value,
            &opts,
        )?;
        self.check_and_commit(file_id, st, &opts)
    }

    /// `DRM_IOCTL_MODE_SETGAMMA`: the ramps, and for atomic devices a
    /// `GAMMA_LUT` built from them (with `DEGAMMA_LUT` and `CTM` cleared).
    pub fn legacy_set_gamma(
        &mut self,
        file_index: usize,
        crtc_id: u32,
        ramps: [Vec<u16>; 3],
    ) -> Result<(), Errno> {
        let file_id = self.files[file_index].id;
        let p = self.p.clone();
        let ci = self.crtc_index(crtc_id).ok_or(Errno::NOENT)?;
        if !self.holds(&self.files[file_index], Obj::Crtc(ci)) {
            return Err(Errno::NOENT);
        }
        if self.config.gamma_size == 0 || ramps[0].len() != self.config.gamma_size as usize {
            return Err(Errno::INVAL);
        }
        if p.gamma_lut != 0 {
            let lut: Vec<DrmColorLut> = (0..ramps[0].len())
                .map(|i| DrmColorLut {
                    red: ramps[0][i],
                    green: ramps[1][i],
                    blue: ramps[2][i],
                    reserved: 0,
                })
                .collect();
            let blob = self.add_blob(slice_bytes(&lut).to_vec(), None);
            let mut st = self.stage();
            pset(&mut st.crtcs[ci], p.gamma_lut, blob as u64);
            pset(&mut st.crtcs[ci], p.degamma_lut, 0);
            pset(&mut st.crtcs[ci], p.ctm, 0);
            st.crtcs_in.insert(ci);
            if let Err(e) = self.check_and_commit(file_id, st, &CommitOpts::legacy()) {
                self.collect_garbage();
                return Err(e);
            }
        }
        self.crtcs[ci].legacy_gamma = ramps;
        Ok(())
    }
}
