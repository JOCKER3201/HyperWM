// Ported from PipeWire 1.6.12 (MIT):
//   src/pipewire/stream.c (pw_stream_new, pw_stream_connect,
//   pw_stream_disconnect, pw_stream_update_params,
//   pw_stream_dequeue_buffer, pw_stream_queue_buffer, pw_stream_flush, the
//   params list, the buffer queues, stream_set_state, impl_send_command,
//   impl_set_param, impl_port_set_param, impl_port_use_buffers,
//   clear_buffers, impl_node_process_output, do_trigger_deprecated, the
//   proxy and core events)
// See LICENSES/pipewire-MIT.txt.
// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// PORT: the stream's node is exported directly as a client node with one
// PORT: output port (as pw_stream does for media types other than audio
// PORT: and video, and pw_filter always does) instead of being wrapped in
// PORT: the adapter (module-adapter, the video converter): a screen-share
// PORT: source sends raw video in the format it negotiated and needs no
// PORT: conversion.
// PORT: the data loop is the owner's thread (the hypertk-core loop the
// PORT: Remote runs on): the frame callbacks that drive the stream come
// PORT: from there, so the process functions run inline instead of being
// PORT: invoked on a separate data thread.
// PORT: the buffer queues are VecDeques of ids instead of spa_ringbuffers;
// PORT: the byte counters (incount/outcount) and pw_time (copy_position)
// PORT: are left out: the contract exposes neither.
// PORT: controls, Props, the process/drained/io_changed/command events and
// PORT: rate matching are not part of the contract and left out.
// PORT: stream events are the contract's callbacks; param_changed reaches
// PORT: the owner only for Format, as format_changed with the parsed
// PORT: format (a cleared format is not reported, as the portal ignores it).
//
// Owner (fleet Picture and tools): unit pipewire-stream; docs/PICTURE.md.

//! The stream: params, buffers, queues and states (`pw_stream`).

use std::cell::RefCell;
use std::collections::VecDeque;
use std::os::fd::OwnedFd;
use std::rc::{Rc, Weak};

use hypertk_core::Registration;
use hypertk_pipewire::{Pod, Properties};

use crate::activation::{Activation, Target};
use crate::buffer::MappedBuffer;
use crate::client_node::{DataDesc, ParamInfo};
use crate::format;
use crate::mem::MemMap;
use crate::remote::{CoreListener, ProxyHandler, RemoteInner};
use crate::spa::{self, errno, io, param};
use crate::{
    BufferLayout, BufferMemory, Error, FrameMeta, NegotiatedFormat, StreamBuffer, StreamEvents,
    StreamParams, StreamState, VideoFormat,
};

/// `MAX_BUFFERS`.
pub(crate) const MAX_BUFFERS: usize = 64;

/// `PARAM_FLAG_LOCKED`.
pub(crate) const PARAM_FLAG_LOCKED: u32 = 1 << 0;

/// `BUFFER_FLAG_DEQUEUED`.
const BUFFER_FLAG_DEQUEUED: u32 = 1 << 1;
/// `BUFFER_FLAG_ADDED`.
const BUFFER_FLAG_ADDED: u32 = 1 << 2;

/// `NODE_*` indexes of the node's param infos.
pub(crate) const NODE_PROP_INFO: usize = 0;
pub(crate) const NODE_PROPS: usize = 1;
pub(crate) const NODE_ENUM_FORMAT: usize = 2;
pub(crate) const NODE_FORMAT: usize = 3;
pub(crate) const NODE_PROCESS_LATENCY: usize = 4;
pub(crate) const N_NODE_PARAMS: usize = 5;

/// `PORT_*` indexes of the port's param infos.
pub(crate) const PORT_ENUM_FORMAT: usize = 0;
pub(crate) const PORT_META: usize = 1;
pub(crate) const PORT_IO: usize = 2;
pub(crate) const PORT_FORMAT: usize = 3;
pub(crate) const PORT_BUFFERS: usize = 4;
pub(crate) const PORT_LATENCY: usize = 5;
pub(crate) const PORT_TAG: usize = 6;
pub(crate) const PORT_CAPABILITY: usize = 7;
pub(crate) const PORT_PEER_CAPABILITY: usize = 8;
pub(crate) const N_PORT_PARAMS: usize = 9;

/// `get_param_index`.
fn param_index(id: u32) -> Option<usize> {
    match id {
        param::PROP_INFO => Some(NODE_PROP_INFO),
        param::PROPS => Some(NODE_PROPS),
        param::ENUM_FORMAT => Some(NODE_ENUM_FORMAT),
        param::FORMAT => Some(NODE_FORMAT),
        param::PROCESS_LATENCY => Some(NODE_PROCESS_LATENCY),
        _ => None,
    }
}

/// `get_port_param_index`.
fn port_param_index(id: u32) -> Option<usize> {
    match id {
        param::ENUM_FORMAT => Some(PORT_ENUM_FORMAT),
        param::META => Some(PORT_META),
        param::IO => Some(PORT_IO),
        param::FORMAT => Some(PORT_FORMAT),
        param::BUFFERS => Some(PORT_BUFFERS),
        param::LATENCY => Some(PORT_LATENCY),
        param::TAG => Some(PORT_TAG),
        param::CAPABILITY => Some(PORT_CAPABILITY),
        param::PEER_CAPABILITY => Some(PORT_PEER_CAPABILITY),
        _ => None,
    }
}

/// `struct spa_param_info` with its `user` counter.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ParamSlot {
    pub id: u32,
    pub flags: u32,
    pub user: u32,
}

impl ParamSlot {
    const fn new(id: u32, flags: u32) -> ParamSlot {
        ParamSlot { id, flags, user: 0 }
    }

    pub fn info(&self) -> ParamInfo {
        ParamInfo {
            id: self.id,
            flags: self.flags,
        }
    }
}

/// `struct param`.
#[derive(Clone, Debug)]
pub(crate) struct Param {
    pub id: u32,
    pub flags: u32,
    pub pod: Pod,
}

/// `enum pw_node_state`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum NodeState {
    Error = -1,
    Creating = 0,
    Suspended = 1,
    Idle = 2,
    Running = 3,
}

/// `enum pw_impl_port_state`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum PortState {
    Error = -1,
    Init = 0,
    Configure = 1,
    Ready = 2,
    Paused = 3,
}

/// An IO area in shared memory.
#[derive(Clone, Debug)]
pub(crate) struct IoArea {
    pub map: Rc<MemMap>,
    pub offset: usize,
}

/// A buffer of the stream (`struct buffer` with its `spa_buffer`).
#[derive(Debug)]
pub(crate) struct BufferSlot {
    pub flags: u32,
    /// The shared metadata and chunks.
    pub mapped: MappedBuffer,
    /// The datas as the daemon described them.
    pub datas: Vec<DataDesc>,
    /// What the owner filled in.
    pub owner: StreamBuffer,
}

/// A mix of the port (`struct mix` of remote-node.c with its
/// `pw_impl_port_mix`).
#[derive(Debug)]
pub(crate) struct Mix {
    /// The mix id (`SPA_ID_INVALID` for the port's own); the peer port of
    /// a link's mix is not needed by an output port.
    pub mix_id: u32,
    /// The mix's IO: `(io[0], io[1])` offsets in `map` (async buffers give
    /// two slots, plain buffers one used for both).
    pub io: Option<(Rc<MemMap>, usize, usize)>,
    /// Maps tagged with this mix (port_set_io), by io id.
    pub io_maps: Vec<(u32, Rc<MemMap>)>,
    /// Whether the mix has buffers (`mix->have_buffers`).
    pub have_buffers: bool,
}

/// The transport of the client node.
#[derive(Debug)]
pub(crate) struct Transport {
    pub activation: Activation,
    pub readfd: Rc<OwnedFd>,
    pub writefd: OwnedFd,
}

/// The mutable state of a stream and its node.
pub(crate) struct State {
    // --- pw_stream
    pub stream_state: StreamState,
    pub error: Option<String>,
    pub error_res: i32,
    pub node_id: Option<u32>,
    pub properties: Properties,
    pub port_props: Properties,
    pub params: Vec<Param>,
    pub node_params: [ParamSlot; N_NODE_PARAMS],
    pub port_params: [ParamSlot; N_PORT_PARAMS],
    pub node_change_mask: u64,
    pub port_change_mask: u64,
    pub node_flags: u64,
    pub port_flags: u64,
    pub buffers: Vec<BufferSlot>,
    pub dequeued: VecDeque<u32>,
    pub queued: VecDeque<u32>,
    /// `impl->io` points at the port's `rt.io`.
    pub io_attached: bool,
    pub disconnecting: bool,
    pub draining: bool,
    pub drained: bool,
    pub using_trigger: bool,
    pub in_trigger: u32,
    pub in_emit_param_changed: u32,
    pub have_peer_capability: bool,
    /// The latency direction the peer reported (`impl->latency`).
    pub latency_direction: Option<u32>,
    // --- the contract's video side
    pub width: u32,
    pub height: u32,
    pub max_framerate: u32,
    pub buffer_counts: (u32, u32, u32),
    pub formats: Vec<VideoFormat>,
    pub format: Option<NegotiatedFormat>,
    pub layout: Option<BufferLayout>,
    pub formats_updated_in_callback: bool,
    // --- the node (pw_impl_node with remote-node.c's node_data)
    pub proxy_id: Option<u32>,
    /// remote-node.c's node listener is attached.
    pub node_listener: bool,
    pub remote_id: u32,
    pub active: bool,
    pub driver: bool,
    pub async_node: bool,
    pub pause_on_idle: bool,
    pub transport_sync: bool,
    pub info_state: NodeState,
    pub pending_state: NodeState,
    pub driving: bool,
    pub prepared: bool,
    pub transport: Option<Transport>,
    pub registration: Option<Registration>,
    pub clock: Option<IoArea>,
    pub position: Option<IoArea>,
    pub node_io_maps: Vec<(u32, Rc<MemMap>)>,
    pub targets: Vec<Target>,
    pub driver_start: u64,
    pub elapsed: u64,
    // --- the port (pw_impl_port)
    pub port_state: PortState,
    /// `port->rt.io`: `(status, buffer_id)`.
    pub port_io: (i32, u32),
    /// The port is in the node's `rt.output_mix` list.
    pub port_added: bool,
    pub mixes: Vec<Mix>,
}

/// A stream and its client node.
pub(crate) struct StreamInner {
    pub remote: Rc<RemoteInner>,
    pub events: StreamEvents,
    pub state: RefCell<State>,
    pub this: Weak<StreamInner>,
}

impl State {
    /// `add_param`; a negative errno when `pod` is not an object.
    pub fn add_param(&mut self, id: u32, flags: u32, pod: &Pod) -> i32 {
        let Some(object) = pod.as_object() else {
            return -errno::EINVAL;
        };
        if object.properties.is_empty() {
            return 0;
        }
        let id = if id == spa::ID_INVALID {
            object.object_id
        } else {
            id
        };
        if id == param::LATENCY {
            // spa_latency_parse: only the direction matters here.
            let direction = object
                .get(spa::latency::DIRECTION)
                .and_then(Pod::as_id)
                .unwrap_or(spa::direction::INPUT);
            if self.node_id.is_some()
                && direction != spa::direction::OUTPUT
                && flags & PARAM_FLAG_LOCKED == 0
            {
                log::warn!("not adding locked Latency param");
                return 0;
            }
        }
        let mut object = object.clone();
        object.object_id = id;
        self.params.push(Param {
            id,
            flags,
            pod: Pod::Object(object),
        });
        if let Some(index) = param_index(id) {
            self.node_change_mask |= spa::node::CHANGE_MASK_PARAMS;
            self.node_params[index].flags |= param::INFO_READ;
            self.node_params[index].user += 1;
        }
        if let Some(index) = port_param_index(id) {
            self.port_change_mask |= spa::node::PORT_CHANGE_MASK_PARAMS;
            self.port_params[index].flags |= param::INFO_READ;
            self.port_params[index].user += 1;
        }
        0
    }

    /// `clear_params`.
    pub fn clear_params(&mut self, id: u32, flags: u32) {
        let before = self.params.len();
        self.params.retain(|p| {
            !(id == spa::ID_INVALID || (p.id == id && (p.flags & PARAM_FLAG_LOCKED) == flags))
        });
        if self.params.len() == before {
            return;
        }
        if id == spa::ID_INVALID {
            self.node_change_mask |= spa::node::CHANGE_MASK_PARAMS;
            for slot in &mut self.node_params {
                slot.flags &= !param::INFO_READ;
                slot.user += 1;
            }
            self.port_change_mask |= spa::node::PORT_CHANGE_MASK_PARAMS;
            for slot in &mut self.port_params {
                slot.flags &= !param::INFO_READ;
                slot.user += 1;
            }
        } else {
            if let Some(index) = param_index(id) {
                self.node_change_mask |= spa::node::CHANGE_MASK_PARAMS;
                self.node_params[index].flags &= !param::INFO_READ;
                self.node_params[index].user += 1;
            }
            if let Some(index) = port_param_index(id) {
                self.port_change_mask |= spa::node::PORT_CHANGE_MASK_PARAMS;
                self.port_params[index].flags &= !param::INFO_READ;
                self.port_params[index].user += 1;
            }
        }
    }

    /// `update_params`.
    pub fn update_params(&mut self, id: u32, flags: u32, params: &[Pod]) -> i32 {
        if id != spa::ID_INVALID {
            self.clear_params(id, flags);
        } else {
            for pod in params {
                if let Some(object) = pod.as_object() {
                    self.clear_params(object.object_id, flags);
                }
            }
        }
        for pod in params {
            let res = self.add_param(id, flags, pod);
            if res < 0 {
                return res;
            }
        }
        0
    }

    /// `enum_params` without a filter: every param with `id`, in order.
    pub fn params_of(&self, id: u32) -> Vec<Pod> {
        self.params
            .iter()
            .filter(|p| p.id == id)
            .map(|p| p.pod.clone())
            .collect()
    }

    /// The `SPA_PARAM_INFO_SERIAL` toggle of `emit_node_info` /
    /// `emit_port_info` for slots whose `user` counted changes; whether
    /// any changed.
    pub fn toggle_serials(slots: &mut [ParamSlot]) -> bool {
        let mut changed = false;
        for slot in slots {
            if slot.user > 0 {
                slot.flags ^= param::INFO_SERIAL;
                slot.user = 0;
                changed = true;
            }
        }
        changed
    }

    /// The default buffer layout of the current format (the portal:
    /// `frameInfoSHM.stride/size` for memfd, nothing for dmabufs).
    pub fn default_layout(&self) -> BufferLayout {
        match &self.format {
            Some(format) if format.modifier.is_none() => {
                let stride = format
                    .width
                    .saturating_mul(format::bytes_per_pixel(format.drm_format));
                BufferLayout {
                    blocks: 1,
                    size: stride.saturating_mul(format.height),
                    stride,
                }
            }
            _ => BufferLayout {
                blocks: 1,
                size: 0,
                stride: 0,
            },
        }
    }

    /// The EnumFormat params of the current formats.
    pub fn enum_formats(&self) -> Vec<Pod> {
        self.formats
            .iter()
            .map(|f| format::enum_format(f, self.width, self.height, self.max_framerate))
            .collect()
    }
}

impl StreamInner {
    /// `pw_stream_new` and `pw_stream_connect(PW_DIRECTION_OUTPUT,
    /// PW_ID_ANY, PW_STREAM_FLAG_DRIVER | PW_STREAM_FLAG_ALLOC_BUFFERS)`.
    pub(crate) fn connect(
        remote: Rc<RemoteInner>,
        params: StreamParams,
        events: StreamEvents,
    ) -> Result<Rc<StreamInner>, Error> {
        if !remote.is_connected() {
            return Err(Error::PipeWire("not connected".to_string()));
        }
        // stream_new: the portal passes media.class = Video/Source.
        let mut properties = Properties::new();
        properties.insert("media.class", "Video/Source");
        properties.insert("media.name", params.name.clone());
        properties.insert("stream.is-live", "true");
        let node_name = remote
            .properties()
            .get("application.name")
            .or_else(|| remote.properties().get("application.process.binary"))
            .map(str::to_string)
            .unwrap_or_else(|| params.name.clone());
        properties.insert("node.name", node_name);
        properties.insert("node.want-driver", "true");

        let inner = Rc::new_cyclic(|this| StreamInner {
            remote: remote.clone(),
            events,
            this: this.clone(),
            state: RefCell::new(State {
                stream_state: StreamState::Unconnected,
                error: None,
                error_res: 0,
                node_id: None,
                properties,
                port_props: Properties::new(),
                params: Vec::new(),
                node_params: [
                    ParamSlot::new(param::PROP_INFO, 0),
                    ParamSlot::new(param::PROPS, param::INFO_WRITE),
                    ParamSlot::new(param::ENUM_FORMAT, 0),
                    ParamSlot::new(param::FORMAT, param::INFO_WRITE),
                    ParamSlot::new(param::PROCESS_LATENCY, param::INFO_READWRITE),
                ],
                port_params: [
                    ParamSlot::new(param::ENUM_FORMAT, 0),
                    ParamSlot::new(param::META, 0),
                    ParamSlot::new(param::IO, 0),
                    ParamSlot::new(param::FORMAT, param::INFO_WRITE),
                    ParamSlot::new(param::BUFFERS, 0),
                    ParamSlot::new(param::LATENCY, param::INFO_WRITE),
                    ParamSlot::new(param::TAG, param::INFO_WRITE),
                    ParamSlot::new(param::CAPABILITY, 0),
                    ParamSlot::new(param::PEER_CAPABILITY, param::INFO_WRITE),
                ],
                node_change_mask: spa::node::CHANGE_MASK_FLAGS
                    | spa::node::CHANGE_MASK_PROPS
                    | spa::node::CHANGE_MASK_PARAMS,
                port_change_mask: spa::node::PORT_CHANGE_MASK_FLAGS
                    | spa::node::PORT_CHANGE_MASK_PROPS
                    | spa::node::PORT_CHANGE_MASK_PARAMS,
                // we're always RT safe
                node_flags: spa::node::FLAG_RT,
                port_flags: spa::node::PORT_FLAG_CAN_ALLOC_BUFFERS,
                buffers: Vec::new(),
                dequeued: VecDeque::new(),
                queued: VecDeque::new(),
                io_attached: false,
                disconnecting: false,
                draining: false,
                drained: false,
                using_trigger: false,
                in_trigger: 0,
                in_emit_param_changed: 0,
                have_peer_capability: false,
                latency_direction: None,
                width: params.width,
                height: params.height,
                max_framerate: params.max_framerate,
                buffer_counts: params.buffers,
                formats: params.formats.clone(),
                format: None,
                layout: None,
                formats_updated_in_callback: false,
                proxy_id: None,
                node_listener: false,
                remote_id: spa::ID_INVALID,
                active: false,
                driver: false,
                async_node: false,
                pause_on_idle: true,
                transport_sync: false,
                info_state: NodeState::Creating,
                pending_state: NodeState::Creating,
                driving: false,
                prepared: false,
                transport: None,
                registration: None,
                clock: None,
                position: None,
                node_io_maps: Vec::new(),
                targets: Vec::new(),
                driver_start: 0,
                elapsed: 0,
                port_state: PortState::Init,
                port_io: (io::STATUS_OK, spa::ID_INVALID),
                port_added: false,
                mixes: Vec::new(),
            }),
        });

        {
            let mut s = inner.state.borrow_mut();
            // clear_params, the given params, add_params.
            s.clear_params(spa::ID_INVALID, 0);
            for pod in s.enum_formats() {
                s.add_param(spa::ID_INVALID, 0, &pod);
            }
            let io_param = io_param(io::BUFFERS, io::BUFFERS_SIZE);
            s.add_param(param::IO, PARAM_FLAG_LOCKED, &io_param);
            let busy = format::meta_param(spa::meta::BUSY, spa::meta::BUSY_SIZE);
            s.add_param(param::META, PARAM_FLAG_LOCKED, &busy);
        }
        inner.stream_set_state(StreamState::Connecting, 0, None);
        {
            let mut s = inner.state.borrow_mut();
            // !PW_STREAM_FLAG_RT_PROCESS, PW_STREAM_FLAG_DRIVER
            if s.properties.get("node.loop.class").is_none() {
                s.properties.insert("node.loop.class", "main");
            }
            s.properties.insert("node.async", "true");
            s.properties.insert("node.driver", "true");
            if s.port_props.get("port.group").is_none() {
                s.port_props.insert("port.group", "stream.0");
            }
            if s.properties.get("node.async") == Some("true") {
                s.node_flags |= spa::node::FLAG_ASYNC;
            }
            // the node's properties (pw_impl_node check_properties).
            if s.properties.get("port.group").is_none() {
                s.properties.insert("port.group", "stream.0");
            }
            s.driver = s.properties.get_bool("node.driver").unwrap_or(false);
            s.async_node = s.properties.get_bool("node.async").unwrap_or(false) && !s.driver;
            s.pause_on_idle = s.properties.get_bool("node.pause-on-idle").unwrap_or(true);
            s.transport_sync = s
                .properties
                .get_bool("node.transport.sync")
                .unwrap_or(false);
            if s.driver {
                s.driving = true;
            }
            // pw_impl_port_add: check_properties and the direction.
            let node_name = s.properties.get("node.name").unwrap_or("node").to_string();
            let path = s.properties.get("object.path").map(str::to_string);
            let prefix = port_prefix(s.properties.get("media.class"));
            s.port_props.insert(
                "object.path",
                format!("{}:{prefix}_0", path.unwrap_or_else(|| node_name.clone())),
            );
            s.port_props.insert("port.name", format!("{prefix}_1"));
            let alias_base = s
                .properties
                .get("node.nick")
                .or_else(|| s.properties.get("node.description"))
                .unwrap_or(&node_name)
                .to_string();
            s.port_props
                .insert("port.alias", format!("{alias_base}:{prefix}_1"));
            s.port_props.insert("port.direction", "out");
            s.port_state = PortState::Configure;
            // pw_impl_node_set_active(true) before the export.
            s.active = true;
        }
        inner.export()?;
        Ok(inner)
    }

    /// `stream_set_state`; whether the state changed.
    pub(crate) fn stream_set_state(
        &self,
        state: StreamState,
        res: i32,
        error: Option<&str>,
    ) -> bool {
        {
            let mut s = self.state.borrow_mut();
            if s.stream_state == state {
                return false;
            }
            s.error = error.map(str::to_string);
            s.error_res = res;
            if state == StreamState::Error {
                log::error!("PipeWire stream error ({res}) {}", error.unwrap_or(""));
            }
            s.stream_state = state;
        }
        if let Some(callback) = self.events.state_changed.clone() {
            callback(state, error);
        }
        true
    }

    /// `emit_param_changed`.
    pub(crate) fn emit_param_changed(&self, id: u32, pod: Option<&Pod>) {
        let first = {
            let mut s = self.state.borrow_mut();
            s.in_emit_param_changed += 1;
            s.in_emit_param_changed == 1
        };
        if first {
            self.param_changed(id, pod);
        }
        self.state.borrow_mut().in_emit_param_changed -= 1;
    }

    /// The owner's side of `param_changed` (the portal's `pwStreamParamChanged`):
    /// a fixed format is reported, then the `Buffers` and `Meta` params are
    /// set unless the owner must fixate a modifier or renegotiated.
    fn param_changed(&self, id: u32, pod: Option<&Pod>) {
        if id != param::FORMAT {
            return;
        }
        let Some(object) = pod.and_then(Pod::as_object) else {
            self.state.borrow_mut().format = None;
            return;
        };
        let raw = format::parse_raw_video(object);
        let negotiated = {
            let mut s = self.state.borrow_mut();
            let drm_format = s
                .formats
                .iter()
                .find(|f| f.spa_format == raw.format)
                .or_else(|| {
                    s.formats
                        .iter()
                        .find(|f| spa::video_format::strip_alpha(f.spa_format) == raw.format)
                })
                .map(|f| f.drm_format)
                .unwrap_or(0);
            let dont_fixate = raw.has_modifier && raw.dont_fixate;
            let modifier_choices = if dont_fixate && raw.modifier_choice.len() >= 2 {
                raw.modifier_choice[1..].to_vec()
            } else {
                Vec::new()
            };
            let negotiated = NegotiatedFormat {
                drm_format,
                modifier: raw.has_modifier.then_some(raw.modifier),
                width: raw.size.0,
                height: raw.size.1,
                max_framerate: raw.max_framerate,
                dont_fixate,
                modifier_choices,
            };
            s.format = Some(negotiated.clone());
            s.layout = None;
            s.formats_updated_in_callback = false;
            negotiated
        };
        if let Some(callback) = self.events.format_changed.clone() {
            callback(&negotiated);
        }
        let params = {
            let s = self.state.borrow();
            if negotiated.dont_fixate || s.formats_updated_in_callback || s.disconnecting {
                return;
            }
            if s.format.as_ref() != Some(&negotiated) {
                return;
            }
            let layout = s.layout.unwrap_or_else(|| s.default_layout());
            let data_type = if negotiated.modifier.is_some() {
                1 << spa::data::DMA_BUF
            } else {
                1 << spa::data::MEM_FD
            };
            format::buffer_params(s.buffer_counts, &layout, data_type)
        };
        self.update_params(spa::ID_INVALID, &params);
    }

    /// `pw_stream_update_params`.
    pub(crate) fn update_params(&self, id: u32, params: &[Pod]) -> i32 {
        let (res, emit) = {
            let mut s = self.state.borrow_mut();
            let res = s.update_params(id, 0, params);
            (res, s.in_emit_param_changed == 0)
        };
        if res < 0 {
            return res;
        }
        if emit {
            self.emit_node_info(false);
            self.emit_port_info(false);
        }
        res
    }

    /// Offers `formats` (EnumFormat params).
    pub(crate) fn update_formats(&self, formats: &[VideoFormat]) -> Result<(), Error> {
        let pods = {
            let mut s = self.state.borrow_mut();
            if s.disconnecting || s.proxy_id.is_none() {
                return Err(Error::InvalidState);
            }
            s.formats = formats.to_vec();
            if s.in_emit_param_changed > 0 {
                s.formats_updated_in_callback = true;
            }
            s.enum_formats()
        };
        let res = self.update_params(param::ENUM_FORMAT, &pods);
        if res < 0 {
            return Err(Error::PipeWire(errno::strerror(res)));
        }
        Ok(())
    }

    /// Changes the size and frame rate, then offers `formats`.
    pub(crate) fn update_video(
        &self,
        width: u32,
        height: u32,
        max_framerate: u32,
        formats: &[VideoFormat],
    ) -> Result<(), Error> {
        {
            let mut s = self.state.borrow_mut();
            s.width = width;
            s.height = height;
            s.max_framerate = max_framerate;
        }
        self.update_formats(formats)
    }

    /// The owner's plane layout of the current format.
    pub(crate) fn set_buffer_layout(&self, layout: BufferLayout) -> Result<(), Error> {
        let params = {
            let mut s = self.state.borrow_mut();
            if s.disconnecting {
                return Err(Error::InvalidState);
            }
            s.layout = Some(layout);
            if s.in_emit_param_changed > 0 {
                // param_changed sets the Buffers param once the callback
                // returns.
                return Ok(());
            }
            let Some(format) = s.format.clone() else {
                return Ok(());
            };
            if format.dont_fixate {
                return Ok(());
            }
            let data_type = if format.modifier.is_some() {
                1 << spa::data::DMA_BUF
            } else {
                1 << spa::data::MEM_FD
            };
            format::buffer_params(s.buffer_counts, &layout, data_type)
        };
        let res = self.update_params(spa::ID_INVALID, &params);
        if res < 0 {
            return Err(Error::PipeWire(errno::strerror(res)));
        }
        Ok(())
    }

    /// `impl_set_param`.
    pub(crate) fn impl_set_param(&self, id: u32, pod: Option<&Pod>) -> i32 {
        match id {
            param::PROPS | param::PROCESS_LATENCY => {}
            _ => return -errno::ENOTSUP,
        }
        self.emit_param_changed(id, pod);
        {
            let s = self.state.borrow();
            if s.stream_state == StreamState::Error {
                return s.error_res;
            }
        }
        self.emit_node_info(false);
        self.emit_port_info(false);
        0
    }

    /// `impl_send_command`.
    pub(crate) fn impl_send_command(&self, id: u32) -> i32 {
        let state = self.state.borrow().stream_state;
        match id {
            spa::command::SUSPEND | spa::command::FLUSH | spa::command::PAUSE => {
                if state == StreamState::Streaming && id != spa::command::FLUSH {
                    self.stream_set_state(StreamState::Paused, 0, None);
                }
            }
            spa::command::START if state == StreamState::Paused => {
                self.stream_set_state(StreamState::Streaming, 0, None);
            }
            _ => {}
        }
        0
    }

    /// `impl_port_set_param`.
    pub(crate) fn impl_port_set_param(&self, id: u32, pod: Option<&Pod>) -> i32 {
        let mut fl = 0;
        {
            let mut s = self.state.borrow_mut();
            if s.disconnecting && pod.is_some() {
                return -errno::EIO;
            }
            match id {
                param::PEER_CAPABILITY => s.have_peer_capability = true,
                param::LATENCY => {
                    // emit_dummy_peer_capability: only the owner would see
                    // it, and the contract has no such event.
                    // parse_latency
                    let direction = pod
                        .and_then(Pod::as_object)
                        .and_then(|o| o.get(spa::latency::DIRECTION))
                        .and_then(Pod::as_id)
                        .unwrap_or(spa::direction::INPUT);
                    if direction != spa::direction::OUTPUT {
                        s.latency_direction = Some(direction);
                        fl = PARAM_FLAG_LOCKED;
                    }
                }
                _ => {}
            }
        }
        let params: Vec<Pod> = pod.cloned().into_iter().collect();
        let res = self.state.borrow_mut().update_params(id, fl, &params);
        if res < 0 {
            return res;
        }
        let mut user = 0;
        if id == param::FORMAT {
            self.clear_buffers();
            user = self.state.borrow().node_params[NODE_FORMAT].user;
        }
        self.emit_param_changed(id, pod);
        let mut res = res;
        {
            let s = self.state.borrow();
            if s.stream_state == StreamState::Error {
                return s.error_res;
            }
            if id == param::FORMAT && user != s.node_params[NODE_FORMAT].user {
                res += 1;
            }
        }
        self.emit_node_info(false);
        self.emit_port_info(false);
        res
    }

    /// `clear_buffers`: the owner is told about every added buffer.
    pub(crate) fn clear_buffers(&self) {
        let removed: Vec<BufferSlot> = {
            let mut s = self.state.borrow_mut();
            let buffers = std::mem::take(&mut s.buffers);
            s.dequeued.clear();
            if s.io_attached && s.port_io.0 == io::STATUS_HAVE_DATA {
                s.port_io = (io::STATUS_OK, spa::ID_INVALID);
            }
            s.queued.clear();
            buffers
        };
        for slot in removed {
            if slot.flags & BUFFER_FLAG_ADDED != 0
                && let Some(callback) = self.events.remove_buffer.clone()
            {
                callback(&slot.owner);
            }
        }
    }

    /// `impl_port_use_buffers` with the buffers the daemon described: the
    /// owner fills each buffer's planes in `add_buffer`.
    pub(crate) fn impl_port_use_buffers(&self, buffers: Vec<(MappedBuffer, Vec<DataDesc>)>) -> i32 {
        if self.state.borrow().disconnecting && !buffers.is_empty() {
            return -errno::EIO;
        }
        self.clear_buffers();
        if buffers.len() > MAX_BUFFERS {
            return -errno::ENOSPC;
        }
        let ids: Vec<u32> = {
            let mut s = self.state.borrow_mut();
            for (id, (mapped, datas)) in buffers.into_iter().enumerate() {
                let memory = datas
                    .first()
                    .and_then(|d| crate::buffer::memory_from_mask(d.data_type));
                s.buffers.push(BufferSlot {
                    flags: 0,
                    mapped,
                    datas,
                    owner: StreamBuffer {
                        id: id as u32,
                        memory: memory.unwrap_or_default(),
                        planes: Vec::new(),
                    },
                });
            }
            (0..s.buffers.len() as u32).collect()
        };
        for id in ids {
            // recycle buffer, SPA_FLAG_SET(ADDED), add_buffer
            let mut owner = {
                let mut s = self.state.borrow_mut();
                let Some(slot) = s.buffers.get_mut(id as usize) else {
                    return -errno::EIO;
                };
                slot.flags |= BUFFER_FLAG_ADDED;
                let owner = std::mem::replace(
                    &mut slot.owner,
                    StreamBuffer {
                        id,
                        memory: BufferMemory::default(),
                        planes: Vec::new(),
                    },
                );
                s.dequeued.push_back(id);
                owner
            };
            let known = {
                let s = self.state.borrow();
                s.buffers
                    .get(id as usize)
                    .and_then(|slot| slot.datas.first())
                    .and_then(|d| crate::buffer::memory_from_mask(d.data_type))
                    .is_some()
            };
            if known && let Some(callback) = self.events.add_buffer.clone() {
                callback(&mut owner);
            } else if !known {
                log::error!("wrong format in add_buffer");
            }
            let mut s = self.state.borrow_mut();
            match s.buffers.get_mut(id as usize) {
                Some(slot) => {
                    crate::buffer::write_plane_chunks(&slot.mapped, &owner);
                    slot.owner = owner;
                }
                None => {
                    // The buffers were cleared from the callback.
                    drop(s);
                    if let Some(callback) = self.events.remove_buffer.clone() {
                        callback(&owner);
                    }
                    return -errno::EIO;
                }
            }
        }
        0
    }

    /// `pw_stream_dequeue_buffer`.
    pub(crate) fn dequeue_buffer(&self) -> Option<u32> {
        let mut s = self.state.borrow_mut();
        let id = s.dequeued.pop_front()?;
        let slot = s.buffers.get(id as usize)?;
        if let Some(count) = slot.mapped.busy_inc()
            && count > 1
        {
            slot.mapped.busy_dec();
            s.dequeued.push_back(id);
            return None;
        }
        s.buffers[id as usize].flags |= BUFFER_FLAG_DEQUEUED;
        Some(id)
    }

    /// the portal's `enqueue` metadata and `pw_stream_queue_buffer`, then
    /// `do_trigger_deprecated` when the stream drives the graph.
    pub(crate) fn queue_buffer(&self, id: u32, meta: &FrameMeta) -> Result<(), Error> {
        let trigger = {
            let mut s = self.state.borrow_mut();
            let frame = s
                .format
                .as_ref()
                .map(|f| (f.width, f.height))
                .unwrap_or((s.width, s.height));
            let Some(slot) = s.buffers.get_mut(id as usize) else {
                return Err(Error::InvalidState);
            };
            if slot.flags & BUFFER_FLAG_DEQUEUED == 0 {
                log::warn!("tried to queue cleared buffer {id}");
                return Err(Error::InvalidState);
            }
            slot.flags &= !BUFFER_FLAG_DEQUEUED;
            slot.mapped.busy_dec();
            slot.mapped.write_frame_meta(meta, frame);
            s.queued.push_back(id);
            s.driving && !s.using_trigger
        };
        if trigger {
            // deprecated: use pw_stream_trigger_process() to drive the
            // stream (the portal only queues).
            self.state.borrow_mut().in_trigger += 1;
            let res = self.process_output();
            self.state.borrow_mut().in_trigger -= 1;
            self.node_ready(res);
        }
        Ok(())
    }

    /// `do_flush` (`pw_stream_flush(stream, false)`): queued buffers go
    /// back to the free queue, then the node gets `Flush`.
    pub(crate) fn flush(&self) {
        {
            let mut s = self.state.borrow_mut();
            while let Some(id) = s.queued.pop_front() {
                s.dequeued.push_back(id);
            }
        }
        self.impl_send_command(spa::command::FLUSH);
    }

    /// `impl_node_process_output`.
    pub(crate) fn process_output(&self) -> i32 {
        let mut s = self.state.borrow_mut();
        if !s.io_attached {
            return -errno::EIO;
        }
        let driver_end = s.driving && s.in_trigger == 0;
        let mut res = s.port_io.0;
        if res != io::STATUS_HAVE_DATA {
            // recycle old buffer
            let old = s.port_io.1;
            if (old as usize) < s.buffers.len() {
                s.dequeued.push_back(old);
            }
            // pop new buffer but only if we are not a driver and
            // completing the cycle.
            if !driver_end && let Some(id) = s.queued.pop_front() {
                s.drained = false;
                s.port_io = (io::STATUS_HAVE_DATA, id);
                res = io::STATUS_HAVE_DATA;
            } else if s.draining || s.drained {
                s.draining = true;
                s.drained = true;
                s.port_io = (io::STATUS_DRAINED, spa::ID_INVALID);
                res = io::STATUS_DRAINED;
            } else {
                s.port_io = (io::STATUS_NEED_DATA, spa::ID_INVALID);
                res = io::STATUS_NEED_DATA;
            }
        } else if driver_end {
            // if we are completing the cycle, don't say we have more data
            res = io::STATUS_NEED_DATA;
        }
        // Not driving and asking for more: the process event would run
        // here; the contract has none, so nothing new was queued.
        res
    }

    /// `proxy_bound_props`.
    fn proxy_bound_props(&self, global_id: u32, props: &Properties) {
        {
            let mut s = self.state.borrow_mut();
            s.node_id = Some(global_id);
            s.properties.update(props);
        }
        self.stream_set_state(StreamState::Paused, 0, None);
    }

    /// `proxy_removed`.
    fn proxy_removed(&self) {
        self.state.borrow_mut().node_id = None;
        self.stream_set_state(StreamState::Unconnected, 0, None);
    }

    /// `stream_disconnect`.
    pub(crate) fn disconnect(&self) {
        let proxy_id = {
            let mut s = self.state.borrow_mut();
            if s.disconnecting {
                return;
            }
            s.disconnecting = true;
            s.proxy_id
        };
        // pw_impl_node_set_active(node, false)
        self.set_active(false);
        if let Some(id) = proxy_id {
            // pw_proxy_destroy: the destroy listeners (remote-node's, then
            // the stream's), then core.destroy.
            self.client_node_removed();
            self.state.borrow_mut().proxy_id = None;
            self.remote.destroy_proxy(id);
            self.proxy_removed();
        } else {
            self.stream_set_state(StreamState::Unconnected, 0, None);
        }
    }

    /// The node id.
    pub(crate) fn node_id(&self) -> Option<u32> {
        self.state.borrow().node_id
    }

    /// `object.serial`.
    pub(crate) fn serial(&self) -> u64 {
        self.state
            .borrow()
            .properties
            .get("object.serial")
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0)
    }

    /// The state.
    pub(crate) fn stream_state(&self) -> StreamState {
        self.state.borrow().stream_state
    }

    /// The weak handle for listeners.
    pub(crate) fn weak(&self) -> Weak<StreamInner> {
        self.this.clone()
    }
}

/// The IO param of the stream (`add_params`) and of the port's mixer
/// (`mix_port_enum_params`).
pub(crate) fn io_param(id: u32, size: u32) -> Pod {
    let mut builder = hypertk_pipewire::PodBuilder::new();
    let object = builder.push_object(spa::types::OBJECT_PARAM_IO, param::IO);
    builder.prop(spa::io_param::ID, 0);
    builder.id(id);
    builder.prop(spa::io_param::SIZE, 0);
    builder.int(size as i32);
    builder.pop(object);
    Pod::parse(&builder.finish())
        .map(|(pod, _)| pod)
        .expect("a POD this crate built parses")
}

/// The prefix of an output port's names (`check_properties`): `capture`
/// for devices (media classes with `Sink` or `Source`), `capture` for
/// duplex and virtual nodes, `output` otherwise.
fn port_prefix(media_class: Option<&str>) -> &'static str {
    match media_class {
        Some(class)
            if class.contains("Duplex")
                || class.contains("Virtual")
                || class.contains("Sink")
                || class.contains("Source") =>
        {
            "capture"
        }
        _ => "output",
    }
}

impl ProxyHandler for StreamInner {
    fn dispatch(&self, opcode: u8, body: &[u8], fds: &mut [Option<OwnedFd>]) {
        match crate::client_node::demarshal(opcode, body, fds) {
            Ok(Some(event)) => self.client_node_event(event),
            Ok(None) => log::debug!("unknown client-node event {opcode}"),
            Err(error) => log::warn!("invalid client-node event {opcode}: {error}"),
        }
    }

    fn bound_props(&self, global_id: u32, props: &Properties) {
        // client_node_bound_props (remote-node), then proxy_bound_props.
        {
            let mut s = self.state.borrow_mut();
            s.remote_id = global_id;
        }
        self.proxy_bound_props(global_id, props);
    }

    fn error(&self, _seq: i32, res: i32, message: &str) {
        // proxy_error: the state is not changed, the owner is told.
        log::debug!("PipeWire stream error {res}: {message}");
        if let Some(callback) = self.events.state_changed.clone() {
            callback(StreamState::Error, Some(message));
        }
    }

    fn removed(&self) {
        // client_node_removed (remote-node), then proxy_removed.
        self.client_node_removed();
        self.state.borrow_mut().proxy_id = None;
        self.proxy_removed();
    }
}

impl CoreListener for StreamInner {
    fn core_error(&self, id: u32, _seq: i32, res: i32, message: &str) {
        if id == crate::remote::ID_CORE && res == -errno::EPIPE {
            self.stream_set_state(StreamState::Unconnected, res, Some(message));
        }
    }
}
