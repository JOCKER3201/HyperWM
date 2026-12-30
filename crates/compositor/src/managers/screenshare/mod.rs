// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The module tree of the screen sharing (shared module list, targeted edits only). Owner (fleet Picture
// and tools): unit capture; docs/PICTURE.md section "Screen sharing". The session, cursor session and
// frame types each have their own module here.

pub mod cursorshare_session;
pub mod screenshare_frame;
pub mod screenshare_manager;
pub mod screenshare_session;
pub mod workspace_capture_source;
