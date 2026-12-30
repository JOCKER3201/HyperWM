// Ported from PipeWire 1.6.12 (MIT):
//   src/modules/module-client-node/remote-node.c (node_export,
//   do_node_init, add_node_update, add_port_update, the client-node
//   events: transport, set_param, set_io, event, command, add_port,
//   remove_port, port_set_param, port_use_buffers, port_set_io,
//   set_activation, port_set_mix_info; client_node_removed, clean_node,
//   clean_transport, node_rt_complete)
//   src/pipewire/impl-node.c (pw_impl_node_set_state, start_node,
//   idle_node, suspend_node, node_update_state, do_node_prepare,
//   do_node_unprepare, activate_target, deactivate_target,
//   pw_impl_node_set_io, process_node, node_on_fd_events, node_ready,
//   check_updates, do_reposition, update_position, trigger_targets)
//   src/pipewire/impl-port.c (pw_impl_port_set_param,
//   pw_impl_port_use_buffers, negotiate_mixer_buffers, pw_impl_port_suspend,
//   the output mixer: port_set_io, tee_process, mix_port_enum_params)
// See LICENSES/pipewire-MIT.txt.
//
// PORT: pw_impl_node, pw_impl_port and the remote-node glue are one
// PORT: object with the stream (the stream is the only node this crate
// PORT: exports, with one output port and its tee mixer); listeners
// PORT: between them are direct calls in upstream's order.
// PORT: the node's spa info and port info reach the client node directly
// PORT: (emit_node_info/emit_port_info send update/port_update) instead of
// PORT: going through pw_impl_node's info merge.
// PORT: before a transport arrives the node has no activation record
// PORT: (upstream uses a local one that nobody else reads): preparing it
// PORT: then only marks it prepared.
// PORT: the reliable tee, latency and the profiler's statistics beyond
// PORT: cpu_load are left out (the stream sets none of them).
// PORT: mlock of buffer memory is left out (mem.allow-mlock defaults to
// PORT: off for clients that do not ask).
//
// Owner (fleet Picture and tools): unit pipewire-stream; docs/PICTURE.md section "The portal and its stream".

//! The stream's node as the daemon sees it: a client node.

use std::os::fd::{AsFd, OwnedFd};
use std::rc::Rc;

use hypertk_core::Interest;
use hypertk_pipewire::Pod;

use crate::activation::{
    self, Activation, CLOCK_FLAG_XRUN_RECOVER, NODE_ACTIVATION_VERSION, SEGMENT_BAR_FLAG_VALID,
    SEGMENT_VIDEO_FLAG_VALID, Target, clock, offsets, position, position_state, segment, status,
};
use crate::buffer::MappedBuffer;
use crate::client_node::{
    self, BufferDesc, DataDesc, DataOut, Event, NodeInfo, PORT_UPDATE_INFO, PORT_UPDATE_PARAMS,
    PortInfo, UPDATE_INFO, UPDATE_PARAMS,
};
use crate::spa::{self, errno, io, param};
use crate::stream::{IoArea, Mix, NodeState, PortState, State, StreamInner, Transport};
use crate::{BufferMemory, Error, StreamState};

/// `DEFAULT_SYNC_TIMEOUT`: 5 seconds.
const DEFAULT_SYNC_TIMEOUT: u64 = 5 * spa::NSEC_PER_SEC;

/// `SYNC_CHECK`, `SYNC_START`, `SYNC_STOP`.
const SYNC_CHECK: u32 = 0;
const SYNC_START: u32 = 1;
const SYNC_STOP: u32 = 2;

impl StreamInner {
    /// `node_export` and `do_node_init`.
    pub(crate) fn export(&self) -> Result<(), Error> {
        let props = self.state.borrow().properties.clone();
        let handler: std::rc::Weak<dyn crate::remote::ProxyHandler> = self.weak();
        let id = self.remote.create_object(
            client_node::FACTORY_CLIENT_NODE,
            client_node::TYPE_INTERFACE_CLIENT_NODE,
            client_node::VERSION_CLIENT_NODE,
            &props,
            handler,
        )?;
        let listener: std::rc::Weak<dyn crate::remote::CoreListener> = self.weak();
        self.remote.add_listener(listener);
        {
            let mut s = self.state.borrow_mut();
            s.proxy_id = Some(id);
            s.node_listener = true;
            s.remote_id = spa::ID_INVALID;
            // create_mix(port, SPA_ID_INVALID, SPA_ID_INVALID)
            s.mixes.push(Mix {
                mix_id: spa::ID_INVALID,
                io: None,
                io_maps: Vec::new(),
                have_buffers: false,
            });
            // The stream's emit_node_info/emit_port_info(full) at
            // set_implementation and port add.
            State::toggle_serials(&mut s.node_params);
            State::toggle_serials(&mut s.port_params);
            s.node_change_mask = 0;
            s.port_change_mask = 0;
        }
        self.add_node_update(
            UPDATE_PARAMS | UPDATE_INFO,
            spa::node::CHANGE_MASK_FLAGS
                | spa::node::CHANGE_MASK_PROPS
                | spa::node::CHANGE_MASK_PARAMS,
        );
        self.add_port_update(PORT_UPDATE_PARAMS | PORT_UPDATE_INFO);
        Ok(())
    }

    /// Sends a client-node method.
    fn send_method(&self, opcode: u8, body: Vec<u8>, fds: Vec<OwnedFd>) {
        let Some(id) = self.state.borrow().proxy_id else {
            return;
        };
        if let Err(error) = self.remote.send(id, opcode, body, fds) {
            log::debug!("cannot send client-node method {opcode}: {error:?}");
        }
    }

    /// `pw_proxy_errorf` on the client node.
    fn proxy_error(&self, res: i32, message: String) {
        let Some(id) = self.state.borrow().proxy_id else {
            return;
        };
        log::error!("client node: {message}");
        self.remote.proxy_error(id, res, &message);
    }

    /// `add_node_update`.
    pub(crate) fn add_node_update(&self, change_mask: u32, info_mask: u64) {
        let (params, info) = {
            let s = self.state.borrow();
            let mut params = Vec::new();
            if change_mask & UPDATE_PARAMS != 0 {
                for slot in &s.node_params {
                    if slot.id == param::INVALID {
                        continue;
                    }
                    params.extend(s.params_of(slot.id));
                }
            }
            let info = (change_mask & UPDATE_INFO != 0).then(|| NodeInfo {
                max_input_ports: 0,
                max_output_ports: 1,
                change_mask: info_mask,
                flags: s.node_flags,
                props: s.properties.clone(),
                params: s.node_params.iter().map(|p| p.info()).collect(),
            });
            (params, info)
        };
        let body = client_node::update(change_mask, &params, info.as_ref());
        self.send_method(client_node::method::UPDATE, body, Vec::new());
    }

    /// `add_port_update` of the output port.
    pub(crate) fn add_port_update(&self, change_mask: u32) {
        let (params, info) = {
            let s = self.state.borrow();
            let mut params = Vec::new();
            if change_mask & PORT_UPDATE_PARAMS != 0 {
                for slot in &s.port_params {
                    match slot.id {
                        param::INVALID => {}
                        param::IO => {
                            // mix_port_enum_params of the port's mixer.
                            params.push(crate::stream::io_param(io::BUFFERS, io::BUFFERS_SIZE));
                            params
                                .push(crate::stream::io_param(io::ASYNC_BUFFERS, io::BUFFERS_SIZE));
                        }
                        id => params.extend(s.params_of(id)),
                    }
                }
            }
            let info = (change_mask & PORT_UPDATE_INFO != 0).then(|| PortInfo {
                change_mask: spa::node::PORT_CHANGE_MASK_FLAGS
                    | spa::node::PORT_CHANGE_MASK_RATE
                    | spa::node::PORT_CHANGE_MASK_PROPS
                    | spa::node::PORT_CHANGE_MASK_PARAMS,
                flags: s.port_flags & !spa::node::PORT_FLAG_DYNAMIC_DATA,
                rate: (0, 1),
                props: s.port_props.clone(),
                params: s.port_params.iter().map(|p| p.info()).collect(),
            });
            (params, info)
        };
        let body = client_node::port_update(
            spa::direction::OUTPUT,
            0,
            change_mask,
            &params,
            info.as_ref(),
        );
        self.send_method(client_node::method::PORT_UPDATE, body, Vec::new());
    }

    /// `emit_node_info(d, false)` and its way to the client node
    /// (`node_info_changed`).
    pub(crate) fn emit_node_info(&self, full: bool) {
        let update = {
            let mut s = self.state.borrow_mut();
            if s.proxy_id.is_none() || !s.node_listener {
                return;
            }
            if full {
                s.node_change_mask |= spa::node::CHANGE_MASK_FLAGS
                    | spa::node::CHANGE_MASK_PROPS
                    | spa::node::CHANGE_MASK_PARAMS;
            }
            let mask = s.node_change_mask;
            s.node_change_mask = 0;
            if mask == 0 {
                None
            } else {
                let params_changed = mask & spa::node::CHANGE_MASK_PARAMS != 0
                    && State::toggle_serials(&mut s.node_params);
                let mut change_mask = UPDATE_INFO;
                let mut info_mask = spa::node::CHANGE_MASK_FLAGS;
                if mask & spa::node::CHANGE_MASK_PROPS != 0 {
                    info_mask |= spa::node::CHANGE_MASK_PROPS;
                }
                if params_changed {
                    change_mask |= UPDATE_PARAMS;
                    info_mask |= spa::node::CHANGE_MASK_PARAMS;
                }
                (params_changed || mask & spa::node::CHANGE_MASK_PROPS != 0)
                    .then_some((change_mask, info_mask))
            }
        };
        if let Some((change_mask, info_mask)) = update {
            self.add_node_update(change_mask, info_mask);
        }
    }

    /// `emit_port_info(d, false)` and its way to the client node
    /// (`node_port_info_changed`).
    pub(crate) fn emit_port_info(&self, full: bool) {
        let update = {
            let mut s = self.state.borrow_mut();
            if s.proxy_id.is_none() || !s.node_listener {
                return;
            }
            if full {
                s.port_change_mask |= spa::node::PORT_CHANGE_MASK_FLAGS
                    | spa::node::PORT_CHANGE_MASK_PROPS
                    | spa::node::PORT_CHANGE_MASK_PARAMS;
            }
            let mask = s.port_change_mask;
            s.port_change_mask = 0;
            let params_changed = mask & spa::node::PORT_CHANGE_MASK_PARAMS != 0
                && State::toggle_serials(&mut s.port_params);
            let mut change_mask = 0;
            if mask & spa::node::PORT_CHANGE_MASK_PROPS != 0 {
                change_mask |= PORT_UPDATE_INFO;
            }
            if params_changed {
                change_mask |= PORT_UPDATE_PARAMS | PORT_UPDATE_INFO;
            }
            (change_mask != 0).then_some(change_mask)
        };
        if let Some(change_mask) = update {
            self.add_port_update(change_mask);
        }
    }

    /// `pw_impl_node_set_active` (`node_active_changed` tells the daemon).
    pub(crate) fn set_active(&self, active: bool) {
        let (changed, listening) = {
            let mut s = self.state.borrow_mut();
            let changed = s.active != active;
            s.active = active;
            (changed, s.node_listener)
        };
        if !changed {
            return;
        }
        if listening {
            self.send_method(
                client_node::method::SET_ACTIVE,
                client_node::set_active(active),
                Vec::new(),
            );
        }
        if !active {
            // node_deactivate
            self.remove_node_from_graph();
        }
    }

    /// A client-node event.
    pub(crate) fn client_node_event(&self, event: Event) {
        match event {
            Event::Transport {
                readfd,
                writefd,
                mem_id,
                offset,
                size,
            } => self.client_node_transport(readfd, writefd, mem_id, offset, size),
            Event::SetParam { id, param, .. } => {
                let res = self.impl_set_param(id, param.as_ref());
                if res < 0 {
                    self.proxy_error(
                        res,
                        format!(
                            "node_set_param({}) failed: {}",
                            param::name(id),
                            errno::strerror(res)
                        ),
                    );
                }
            }
            Event::SetIo {
                id,
                mem_id,
                offset,
                size,
            } => self.client_node_set_io(id, mem_id, offset, size),
            Event::Event(pod) => {
                let id = pod.as_object().map(|o| o.object_id).unwrap_or(0);
                log::warn!("unhandled node event {id}");
            }
            Event::Command(pod) => self.client_node_command(&pod),
            Event::AddPort { .. } => {
                log::warn!("add port not supported");
                self.proxy_error(-errno::ENOTSUP, "add port not supported".to_string());
            }
            Event::RemovePort { .. } => {
                log::warn!("remove port not supported");
                self.proxy_error(-errno::ENOTSUP, "remove port not supported".to_string());
            }
            Event::PortSetParam {
                direction,
                port_id,
                id,
                param,
                ..
            } => self.client_node_port_set_param(direction, port_id, id, param),
            Event::PortUseBuffers {
                direction,
                port_id,
                mix_id,
                flags,
                buffers,
            } => self.client_node_port_use_buffers(direction, port_id, mix_id, flags, buffers),
            Event::PortSetIo {
                direction,
                port_id,
                mix_id,
                id,
                mem_id,
                offset,
                size,
            } => self.client_node_port_set_io(direction, port_id, mix_id, id, mem_id, offset, size),
            Event::SetActivation {
                node_id,
                signalfd,
                mem_id,
                offset,
                size,
            } => self.client_node_set_activation(node_id, signalfd, mem_id, offset, size),
            Event::PortSetMixInfo {
                direction,
                port_id,
                mix_id,
                peer_id,
                ..
            } => {
                let res = self.client_node_port_set_mix_info(direction, port_id, mix_id, peer_id);
                if res < 0 {
                    log::debug!("port_set_mix_info: {}", errno::strerror(res));
                }
            }
        }
    }

    /// `client_node_transport`.
    fn client_node_transport(
        &self,
        readfd: OwnedFd,
        writefd: OwnedFd,
        mem_id: u32,
        offset: u32,
        size: u32,
    ) {
        self.clean_transport();
        let activation = match self.remote.map(mem_id, offset, size) {
            Ok(map) => match Activation::new(map) {
                Some(activation) => activation,
                None => {
                    log::warn!("remote-node: activation of {size} bytes is too small");
                    return;
                }
            },
            Err(res) => {
                log::warn!(
                    "remote-node: can't map activation: {}",
                    errno::strerror(res)
                );
                return;
            }
        };
        let map = activation.map().clone();
        let readfd = Rc::new(readfd);
        let reregister = {
            let mut s = self.state.borrow_mut();
            s.transport = Some(Transport {
                activation: activation.clone(),
                readfd: readfd.clone(),
                writefd,
            });
            s.registration.take();
            s.prepared
        };
        self.node_set_io(
            spa::io::CLOCK,
            Some(IoArea {
                map: map.clone(),
                offset: offsets::POSITION + position::CLOCK,
            }),
            clock::SIZE,
        );
        self.node_set_io(
            spa::io::POSITION,
            Some(IoArea {
                map,
                offset: offsets::POSITION,
            }),
            position::SIZE,
        );
        activation.set_u32(offsets::CLIENT_VERSION, NODE_ACTIVATION_VERSION);
        if reregister {
            self.register_source();
        }
        if self.state.borrow().active {
            self.send_method(
                client_node::method::SET_ACTIVE,
                client_node::set_active(true),
                Vec::new(),
            );
        }
    }

    /// `clean_transport`.
    fn clean_transport(&self) {
        let mut s = self.state.borrow_mut();
        if s.transport.is_none() {
            return;
        }
        s.targets.clear();
        s.node_io_maps.clear();
        s.clock = None;
        s.position = None;
        s.registration = None;
        s.transport = None;
    }

    /// `pw_impl_node_set_io` (Clock and Position; other areas go to the
    /// stream, which has no use for them).
    fn node_set_io(&self, id: u32, area: Option<IoArea>, size: usize) -> i32 {
        let mut s = self.state.borrow_mut();
        match id {
            spa::io::POSITION => {
                if area.is_some() && size < position::SIZE {
                    return -errno::EINVAL;
                }
                s.position = area;
            }
            spa::io::CLOCK => {
                if area.is_some() && size < clock::SIZE {
                    return -errno::EINVAL;
                }
                s.clock = area;
            }
            _ => {}
        }
        let clock_id = s
            .clock
            .as_ref()
            .map(|c| c.map.read_u32(c.offset + clock::ID));
        let position_clock_id = s
            .position
            .as_ref()
            .map(|p| p.map.read_u32(p.offset + position::CLOCK + clock::ID));
        s.driving = s.driver
            && clock_id.is_some()
            && position_clock_id.is_some()
            && clock_id == position_clock_id;
        if let (Some(position_clock_id), Some(transport)) =
            (position_clock_id, s.transport.as_ref())
        {
            transport
                .activation
                .set_u32(offsets::ACTIVE_DRIVER_ID, position_clock_id);
        }
        0
    }

    /// `client_node_set_io`.
    fn client_node_set_io(&self, id: u32, mem_id: u32, offset: u32, size: u32) {
        let area = if mem_id == spa::ID_INVALID {
            None
        } else {
            match self.remote.map(mem_id, offset, size) {
                Ok(map) => Some(map),
                Err(res) => {
                    log::warn!("can't map memory id {mem_id}");
                    self.proxy_error(res, format!("node_set_io failed: {}", errno::strerror(res)));
                    return;
                }
            }
        };
        let res = self.node_set_io(
            id,
            area.clone().map(|map| IoArea { map, offset: 0 }),
            if area.is_some() { size as usize } else { 0 },
        );
        {
            let mut s = self.state.borrow_mut();
            s.node_io_maps.retain(|(io_id, _)| *io_id != id);
            if let Some(map) = area {
                s.node_io_maps.push((id, map));
            }
        }
        if res < 0 {
            self.proxy_error(res, format!("node_set_io failed: {}", errno::strerror(res)));
        }
    }

    /// `client_node_command`.
    fn client_node_command(&self, command: &Pod) {
        let id = command.as_object().map(|o| o.object_id).unwrap_or(u32::MAX);
        let (state, what) = match id {
            spa::command::PAUSE => (Some(NodeState::Idle), "pause"),
            spa::command::START => (Some(NodeState::Running), "start"),
            spa::command::SUSPEND => (Some(NodeState::Suspended), "suspend"),
            _ => (None, ""),
        };
        let res = match state {
            Some(state) => self.set_node_state(state),
            None => self.impl_send_command(id),
        };
        if res < 0 {
            log::warn!("node {what} failed");
            if state.is_some() {
                self.proxy_error(res, format!("{what} failed"));
            } else {
                self.proxy_error(
                    res,
                    format!("command {id} error: {} ({res})", errno::strerror(res)),
                );
            }
        }
    }

    /// `client_node_port_set_param`.
    fn client_node_port_set_param(
        &self,
        direction: u32,
        port_id: u32,
        id: u32,
        param: Option<Pod>,
    ) {
        let res = if direction != spa::direction::OUTPUT || port_id != 0 {
            -errno::EINVAL
        } else {
            self.port_set_param(id, param.as_ref())
        };
        if res < 0 {
            log::error!("port set_param {id}: {}", errno::strerror(res));
            self.proxy_error(
                res,
                format!(
                    "port_set_param({}) failed: {}",
                    param::name(id),
                    errno::strerror(res)
                ),
            );
            return;
        }
        if id == param::FORMAT {
            // clear_buffers of the port's mixes.
            let mut s = self.state.borrow_mut();
            for mix in &mut s.mixes {
                mix.have_buffers = false;
            }
        }
    }

    /// `pw_impl_port_set_param` of the output port.
    fn port_set_param(&self, id: u32, param: Option<&Pod>) -> i32 {
        if id == param::FORMAT {
            // do_remove_port, spa_node_port_set_io(Buffers, NULL)
            let mut s = self.state.borrow_mut();
            s.port_added = false;
            s.io_attached = false;
        }
        let res = self.impl_port_set_param(id, param);
        if id == param::FORMAT {
            let mut s = self.state.borrow_mut();
            // setting the format always destroys the negotiated buffers
            s.port_state = match param.and_then(Pod::as_object) {
                None => PortState::Configure,
                Some(_) if res < 0 => PortState::Configure,
                Some(object) if !crate::format::is_fixated(object) => PortState::Configure,
                Some(_) => PortState::Ready,
            };
        }
        res
    }

    /// `client_node_port_use_buffers`.
    fn client_node_port_use_buffers(
        &self,
        direction: u32,
        port_id: u32,
        mix_id: u32,
        flags: u32,
        buffers: Vec<BufferDesc>,
    ) {
        let found = direction == spa::direction::OUTPUT
            && port_id == 0
            && self.state.borrow().mixes.iter().any(|m| m.mix_id == mix_id);
        if !found {
            self.use_buffers_error(direction, port_id, mix_id, -errno::ENOENT);
            return;
        }
        if buffers.len() > crate::stream::MAX_BUFFERS {
            return;
        }
        // clear previous buffers
        self.port_use_buffers(mix_id, 0, Vec::new());

        let mut mapped = Vec::with_capacity(buffers.len());
        for desc in &buffers {
            let map = match self.remote.map(desc.mem_id, desc.offset, desc.size) {
                Ok(map) => map,
                Err(res) => {
                    self.use_buffers_error(direction, port_id, mix_id, res);
                    return;
                }
            };
            let buffer = match MappedBuffer::new(map, desc) {
                Ok(buffer) => buffer,
                Err(res) => {
                    self.use_buffers_error(direction, port_id, mix_id, res);
                    return;
                }
            };
            if flags & spa::node::BUFFERS_FLAG_ALLOC == 0 {
                for data in &desc.datas {
                    match data.data_type {
                        spa::data::MEM_ID => {
                            if self.remote.mem_block(data.data_id).is_none() {
                                log::error!("unknown buffer mem {}", data.data_id);
                                self.use_buffers_error(direction, port_id, mix_id, -errno::ENODEV);
                                return;
                            }
                        }
                        spa::data::MEM_PTR => {
                            let size = buffer.map().size() as u64;
                            if u64::from(data.data_id) > size
                                || u64::from(data.maxsize) > size - u64::from(data.data_id)
                            {
                                self.use_buffers_error(direction, port_id, mix_id, -errno::EINVAL);
                                return;
                            }
                        }
                        other => log::warn!("unknown buffer data type {other}"),
                    }
                }
            }
            mapped.push((buffer, desc.datas.clone()));
        }
        let res = self.port_use_buffers(mix_id, flags, mapped);
        if res < 0 {
            self.port_use_buffers(mix_id, 0, Vec::new());
            self.use_buffers_error(direction, port_id, mix_id, res);
            return;
        }
        if flags & spa::node::BUFFERS_FLAG_ALLOC != 0 {
            self.send_port_buffers(direction, port_id, mix_id);
        }
    }

    /// The error of `client_node_port_use_buffers`.
    fn use_buffers_error(&self, direction: u32, port_id: u32, mix_id: u32, res: i32) {
        log::error!(
            "port use_buffers({direction}:{port_id}:{}): {res} {}",
            mix_id as i32,
            errno::strerror(res)
        );
        self.proxy_error(
            res,
            format!(
                "port_use_buffers({direction}:{port_id}:{}) error: {}",
                mix_id as i32,
                errno::strerror(res)
            ),
        );
    }

    /// `pw_impl_port_use_buffers` with `negotiate_mixer_buffers` (the
    /// output tee negotiates nothing: the buffers go to the stream).
    fn port_use_buffers(
        &self,
        mix_id: u32,
        _flags: u32,
        buffers: Vec<(MappedBuffer, Vec<DataDesc>)>,
    ) -> i32 {
        let n_buffers = buffers.len();
        let port_state = self.state.borrow().port_state;
        if n_buffers == 0 && port_state <= PortState::Ready {
            return 0;
        }
        if n_buffers > 0 && port_state < PortState::Ready {
            return -errno::EIO;
        }
        if n_buffers == 0 {
            let mut s = self.state.borrow_mut();
            if let Some(mix) = s.mixes.iter_mut().find(|m| m.mix_id == mix_id) {
                mix.have_buffers = false;
            }
            s.port_state = PortState::Ready;
        }
        let mut res = 0;
        if self.state.borrow().port_state == PortState::Ready {
            {
                // spa_node_port_set_io(Buffers, NULL), do_remove_port
                let mut s = self.state.borrow_mut();
                s.io_attached = false;
                s.port_added = false;
            }
            res = self.impl_port_use_buffers(buffers);
            if res >= 0 && n_buffers > 0 {
                let mut s = self.state.borrow_mut();
                // spa_node_port_set_io(Buffers, &port->rt.io), do_add_port
                s.io_attached = true;
                s.port_added = true;
                s.port_state = PortState::Paused;
                if let Some(mix) = s.mixes.iter_mut().find(|m| m.mix_id == mix_id) {
                    mix.have_buffers = true;
                }
            } else if res < 0 {
                log::error!(
                    "negotiate buffers on node: {res} ({})",
                    errno::strerror(res)
                );
                self.state.borrow_mut().port_state = PortState::Error;
            }
        }
        res
    }

    /// `pw_client_node_port_buffers` with the datas the owner filled.
    fn send_port_buffers(&self, direction: u32, port_id: u32, mix_id: u32) {
        let buffers: Vec<Vec<DataOut>> = {
            let s = self.state.borrow();
            s.buffers
                .iter()
                .map(|slot| {
                    let planes = &slot.owner.planes;
                    let memory_type = crate::buffer::data_type(slot.owner.memory);
                    slot.datas
                        .iter()
                        .enumerate()
                        .map(|(index, desc)| {
                            if planes.is_empty() {
                                // add_buffer did not fill the buffer.
                                return DataOut {
                                    data_type: desc.data_type,
                                    fd: None,
                                    flags: desc.flags,
                                    mapoffset: desc.mapoffset,
                                    maxsize: desc.maxsize,
                                };
                            }
                            match planes.get(index) {
                                Some(plane) => {
                                    let mut flags = spa::data::FLAG_READABLE;
                                    if slot.owner.memory == BufferMemory::MemFd {
                                        flags |= spa::data::FLAG_MAPPABLE;
                                    }
                                    DataOut {
                                        data_type: memory_type,
                                        fd: plane.fd.try_clone().ok(),
                                        flags,
                                        mapoffset: 0,
                                        maxsize: plane.size,
                                    }
                                }
                                None => DataOut {
                                    data_type: memory_type,
                                    fd: None,
                                    flags: desc.flags,
                                    mapoffset: 0,
                                    maxsize: 0,
                                },
                            }
                        })
                        .collect()
                })
                .collect()
        };
        let (body, fds) = client_node::port_buffers(direction, port_id, mix_id, buffers);
        self.send_method(client_node::method::PORT_BUFFERS, body, fds);
    }

    /// `client_node_port_set_io`.
    #[allow(clippy::too_many_arguments)]
    fn client_node_port_set_io(
        &self,
        direction: u32,
        port_id: u32,
        mix_id: u32,
        id: u32,
        mem_id: u32,
        offset: u32,
        size: u32,
    ) {
        let found = direction == spa::direction::OUTPUT
            && port_id == 0
            && self.state.borrow().mixes.iter().any(|m| m.mix_id == mix_id);
        if !found {
            self.proxy_error(
                -errno::ENOENT,
                format!("port_set_io failed: {}", errno::strerror(-errno::ENOENT)),
            );
            return;
        }
        let map = if mem_id == spa::ID_INVALID {
            None
        } else {
            match self.remote.map(mem_id, offset, size) {
                Ok(map) => Some(map),
                Err(res) => {
                    log::warn!("can't map memory id {mem_id}");
                    self.proxy_error(res, format!("port_set_io failed: {}", errno::strerror(res)));
                    return;
                }
            }
        };
        let mut s = self.state.borrow_mut();
        let Some(mix) = s.mixes.iter_mut().find(|m| m.mix_id == mix_id) else {
            return;
        };
        // port_set_io of the mixer: Buffers and AsyncBuffers.
        if (id == io::BUFFERS || id == io::ASYNC_BUFFERS) && mix.mix_id != spa::ID_INVALID {
            match &map {
                Some(map) if size >= io::BUFFERS_SIZE => {
                    if size >= io::ASYNC_BUFFERS_SIZE {
                        // io[0] = &ab->buffers[direction], io[1] =
                        // &ab->buffers[direction ^ 1]
                        let own = spa::direction::OUTPUT as usize * 8;
                        let other = (spa::direction::OUTPUT ^ 1) as usize * 8;
                        mix.io = Some((map.clone(), own, other));
                    } else {
                        mix.io = Some((map.clone(), 0, 0));
                    }
                }
                _ => mix.io = None,
            }
        }
        mix.io_maps.retain(|(io_id, _)| *io_id != id);
        if let Some(map) = map {
            mix.io_maps.push((id, map));
        }
    }

    /// `client_node_set_activation`.
    fn client_node_set_activation(
        &self,
        node_id: u32,
        signalfd: Option<OwnedFd>,
        mem_id: u32,
        offset: u32,
        size: u32,
    ) {
        if mem_id == spa::ID_INVALID {
            let removed = {
                let mut s = self.state.borrow_mut();
                let position = s.targets.iter().position(|t| t.id == node_id);
                position.map(|index| s.targets.remove(index))
            };
            match removed {
                Some(target) => self.remove_target(target),
                None => {
                    log::error!(
                        "set activation {node_id}: {}",
                        errno::strerror(-errno::ENOENT)
                    );
                    self.proxy_error(
                        -errno::ENOENT,
                        format!("set_activation: {}", errno::strerror(-errno::ENOENT)),
                    );
                }
            }
            return;
        }
        let activation = match self.remote.map(mem_id, offset, size) {
            Ok(map) => Activation::new(map),
            Err(res) => {
                self.proxy_error(res, format!("set_activation: {}", errno::strerror(res)));
                return;
            }
        };
        let (Some(activation), Some(fd)) = (activation, signalfd) else {
            self.proxy_error(
                -errno::EINVAL,
                format!("set_activation: {}", errno::strerror(-errno::EINVAL)),
            );
            return;
        };
        let mut s = self.state.borrow_mut();
        // pw_impl_node_add_target: activate_target when prepared (an
        // exported node does not count itself in the target's required).
        let active = s.prepared;
        s.targets.push(Target {
            id: node_id,
            activation,
            fd: Rc::new(fd),
            active,
        });
    }

    /// `pw_impl_node_remove_target` (`do_remove_target`) and `clear_link`.
    fn remove_target(&self, mut target: Target) {
        let s = self.state.borrow();
        if s.prepared && target.active {
            let old = s
                .transport
                .as_ref()
                .map(|t| t.activation.status())
                .unwrap_or(status::INACTIVE);
            let trigger = if status::pending_trigger(old) {
                activation::now_ns()
            } else {
                0
            };
            deactivate_target(s.async_node, &mut target, trigger);
        }
    }

    /// `client_node_port_set_mix_info`.
    fn client_node_port_set_mix_info(
        &self,
        direction: u32,
        port_id: u32,
        mix_id: u32,
        peer_id: u32,
    ) -> i32 {
        let mut s = self.state.borrow_mut();
        let exists = s.mixes.iter().position(|m| m.mix_id == mix_id);
        if peer_id == spa::ID_INVALID {
            let Some(index) = exists else {
                return -errno::EINVAL;
            };
            // clear_mix
            s.mixes.remove(index);
        } else {
            if exists.is_some() {
                return -errno::EEXIST;
            }
            if direction != spa::direction::OUTPUT || port_id != 0 {
                return -errno::ENOENT;
            }
            log::debug!("mix {mix_id} for peer {peer_id}");
            s.mixes.push(Mix {
                mix_id,
                io: None,
                io_maps: Vec::new(),
                have_buffers: false,
            });
        }
        0
    }

    /// `client_node_removed`: the node is suspended and cleaned.
    pub(crate) fn client_node_removed(&self) {
        {
            let mut s = self.state.borrow_mut();
            if s.proxy_id.is_none() {
                return;
            }
            // spa_hook_remove(&data->node_listener): the node's changes
            // no longer reach the client node.
            s.node_listener = false;
        }
        self.set_node_state(NodeState::Suspended);
        self.clean_node();
    }

    /// `clean_node`.
    fn clean_node(&self) {
        {
            let mut s = self.state.borrow_mut();
            s.mixes.clear();
        }
        self.clean_transport();
    }

    /// `pw_impl_node_set_state`.
    pub(crate) fn set_node_state(&self, state: NodeState) -> i32 {
        let old = self.state.borrow().pending_state;
        let res = match state {
            NodeState::Creating => return -errno::EIO,
            NodeState::Suspended => self.suspend_node(),
            NodeState::Idle => self.idle_node(),
            NodeState::Running => {
                if self.state.borrow().active {
                    self.start_node()
                } else {
                    0
                }
            }
            NodeState::Error => 0,
        };
        if res < 0 {
            return res;
        }
        if old != state {
            self.state.borrow_mut().pending_state = state;
            // exported nodes complete immediately (on_state_complete).
            self.node_update_state(state, 0);
        }
        res
    }

    /// `idle_node`.
    fn idle_node(&self) -> i32 {
        {
            let s = self.state.borrow();
            if s.pending_state <= NodeState::Idle || !s.pause_on_idle {
                return 0;
            }
        }
        self.remove_node_from_graph();
        self.impl_send_command(spa::command::PAUSE)
    }

    /// `start_node`.
    fn start_node(&self) -> i32 {
        let (pending, driving_driver) = {
            let s = self.state.borrow();
            (s.pending_state, s.driving && s.driver)
        };
        if pending >= NodeState::Running {
            return 0;
        }
        if !driving_driver {
            self.impl_send_command(spa::command::START)
        } else {
            // driver nodes will wait until all other nodes are started
            errno::EBUSY
        }
    }

    /// `suspend_node`.
    fn suspend_node(&self) -> i32 {
        {
            let s = self.state.borrow();
            if s.info_state > NodeState::Creating && s.info_state <= NodeState::Suspended {
                return 0;
            }
        }
        self.remove_node_from_graph();
        let res = self.impl_send_command(spa::command::SUSPEND);
        // pw_impl_port_suspend: unset the format.
        let res2 = self.port_set_param(param::FORMAT, None);
        if res2 < 0 {
            log::warn!("error unset format: {}", errno::strerror(res2));
        }
        self.state.borrow_mut().port_state = PortState::Configure;
        self.node_update_state(NodeState::Suspended, 0);
        res
    }

    /// `node_update_state`.
    fn node_update_state(&self, state: NodeState, res: i32) {
        let old = self.state.borrow().info_state;
        match state {
            NodeState::Running => {
                if res >= 0 {
                    self.add_node_to_graph();
                }
                let driving_driver = {
                    let s = self.state.borrow();
                    s.driving && s.driver
                };
                if driving_driver {
                    self.impl_send_command(spa::command::START);
                }
            }
            NodeState::Idle | NodeState::Suspended | NodeState::Error => {
                let pause_on_idle = self.state.borrow().pause_on_idle;
                if (state != NodeState::Idle || pause_on_idle) && old != NodeState::Creating {
                    self.remove_node_from_graph();
                }
            }
            NodeState::Creating => {}
        }
        {
            let mut s = self.state.borrow_mut();
            s.info_state = state;
            s.pending_state = state;
        }
        if old != state && state == NodeState::Error {
            // node_state_changed of the stream
            self.stream_set_state(StreamState::Error, -errno::EIO, None);
        }
    }

    /// `add_node_to_graph` (`do_node_prepare`).
    fn add_node_to_graph(&self) {
        {
            let mut s = self.state.borrow_mut();
            if s.prepared {
                return;
            }
            if let Some(transport) = s.transport.as_ref() {
                // clear the eventfd in case it was written to while the
                // node was stopped
                match activation::eventfd_read(transport.readfd.as_ref()) {
                    Ok(_) | Err(rustix::io::Errno::AGAIN) => {}
                    Err(error) => log::warn!("read failed {error}"),
                }
                transport.activation.set_status(status::FINISHED);
            }
            for target in &mut s.targets {
                activate_target(target);
            }
            s.prepared = true;
        }
        self.register_source();
    }

    /// Adds the node's eventfd to the loop.
    fn register_source(&self) {
        let fd = {
            let s = self.state.borrow();
            if !s.prepared || s.registration.is_some() {
                return;
            }
            match s.transport.as_ref() {
                Some(transport) => transport.readfd.clone(),
                None => return,
            }
        };
        let weak = self.weak();
        let registration =
            self.remote
                .event_loop()
                .add_fd(fd.as_fd(), Interest::READABLE, move |readiness| {
                    if let Some(stream) = weak.upgrade() {
                        stream.node_on_fd_events(readiness);
                    }
                });
        match registration {
            Ok(registration) => self.state.borrow_mut().registration = Some(registration),
            Err(error) => log::warn!("cannot watch the node's eventfd: {error}"),
        }
    }

    /// `remove_node_from_graph` (`do_node_unprepare`).
    fn remove_node_from_graph(&self) {
        let mut s = self.state.borrow_mut();
        if !s.prepared {
            return;
        }
        let old = s
            .transport
            .as_ref()
            .map(|t| t.activation.xchg_status(status::INACTIVE))
            .unwrap_or(status::INACTIVE);
        let trigger = if status::pending_trigger(old) {
            activation::now_ns()
        } else {
            0
        };
        s.registration = None;
        let async_node = s.async_node;
        for target in &mut s.targets {
            deactivate_target(async_node, target, trigger);
        }
        s.prepared = false;
    }

    /// `node_on_fd_events`.
    fn node_on_fd_events(&self, readiness: hypertk_core::Readiness) {
        if readiness.contains(hypertk_core::Readiness::ERROR)
            || readiness.contains(hypertk_core::Readiness::HANGUP)
        {
            log::warn!("got socket error {:#x}", readiness.0);
            return;
        }
        if !readiness.contains(hypertk_core::Readiness::READABLE) {
            return;
        }
        let Some(fd) = self
            .state
            .borrow()
            .transport
            .as_ref()
            .map(|t| t.readfd.clone())
        else {
            return;
        };
        let nsec = activation::now_ns();
        match activation::eventfd_read(fd.as_ref()) {
            Ok(cmd) => {
                if cmd > 1 {
                    log::info!("client missed {} wakeups", cmd - 1);
                    if let Some(transport) = self.state.borrow().transport.as_ref() {
                        transport
                            .activation
                            .update_xrun_stats((cmd - 1) as u32, nsec / 1000, 0);
                    }
                }
                self.process_node(nsec);
            }
            Err(rustix::io::Errno::AGAIN) => {}
            Err(error) => log::warn!("read failed {error}"),
        }
    }

    /// `process_node`.
    pub(crate) fn process_node(&self, nsec: u64) -> i32 {
        let (a, prepared, transport_sync, port_added) = {
            let s = self.state.borrow();
            let Some(transport) = s.transport.as_ref() else {
                return 0;
            };
            (
                transport.activation.clone(),
                s.prepared,
                s.transport_sync,
                s.port_added,
            )
        };
        if !a.cas_status(status::TRIGGERED, status::AWAKE) {
            return 0;
        }
        a.set_u64(offsets::AWAKE_TIME, nsec);
        // when transport sync is not supported, just clear the flag
        if !transport_sync {
            a.set_bits(activation::BIT_PENDING_SYNC, false);
        }
        let status_value = if prepared {
            // process the actual node
            let status_value = self.process_output();
            // process output tee
            if status_value & io::STATUS_HAVE_DATA != 0 && port_added {
                self.tee_process();
            }
            status_value
        } else {
            io::STATUS_HAVE_DATA
        };
        a.set_state_status(status_value);
        let nsec = activation::now_ns();
        let was_awake = a.cas_status(status::AWAKE, status::FINISHED);
        a.set_u64(offsets::FINISH_TIME, nsec);
        let (driving, async_node, driver_start) = {
            let s = self.state.borrow();
            (s.driving, s.async_node, s.driver_start)
        };
        if !driving {
            if (!async_node || a.u32(offsets::SERVER_VERSION) < 1) && was_awake {
                self.trigger_targets(nsec);
            }
        } else {
            // calculate CPU time when finished
            a.set_u64(offsets::SIGNAL_TIME, driver_start);
            a.calculate_stats();
            self.node_rt_complete(&a);
        }
        if status_value & io::STATUS_DRAINED != 0 {
            // node_drained
            let mut s = self.state.borrow_mut();
            if s.draining && s.drained {
                s.draining = false;
                if s.io_attached {
                    s.port_io.0 = io::STATUS_NEED_DATA;
                }
            }
        }
        status_value
    }

    /// `node_rt_complete`.
    fn node_rt_complete(&self, a: &Activation) {
        let s = self.state.borrow();
        if !s.driving || a.u32(offsets::FLAGS) & activation::flag::PROFILER == 0 {
            return;
        }
        if let Some(transport) = s.transport.as_ref()
            && let Err(error) = activation::eventfd_write(&transport.writefd, 1)
        {
            log::warn!("node write failed {error}");
        }
    }

    /// `trigger_targets`.
    fn trigger_targets(&self, nsec: u64) {
        let s = self.state.borrow();
        for target in &s.targets {
            target.trigger(nsec);
        }
    }

    /// `tee_process`: the port's buffer goes to every mix.
    fn tee_process(&self) {
        let mut s = self.state.borrow_mut();
        let cycle = s
            .position
            .as_ref()
            .map(|p| p.map.read_u32(p.offset + position::CLOCK + clock::CYCLE) & 1)
            .unwrap_or(0);
        let (status_value, buffer_id) = s.port_io;
        for mix in &s.mixes {
            if let Some((map, io0, io1)) = &mix.io {
                let at = if cycle == 0 { *io0 } else { *io1 };
                map.write_i32(at, status_value);
                map.write_u32(at + 4, buffer_id);
            }
        }
        s.port_io.0 = io::STATUS_NEED_DATA;
    }

    /// `node_ready`: the start of a cycle of the graph this node drives.
    pub(crate) fn node_ready(&self, status_value: i32) -> i32 {
        let (a, cl, prepared, driving) = {
            let s = self.state.borrow();
            let Some(transport) = s.transport.as_ref() else {
                return -errno::EIO;
            };
            (
                transport.activation.clone(),
                s.position.clone(),
                s.prepared,
                s.driving,
            )
        };
        if !prepared {
            log::info!("ready non-active node");
            return -errno::EIO;
        }
        if !driving {
            log::warn!("ready non-driver node");
            return -errno::EIO;
        }
        let Some(cl) = cl else {
            return -errno::EIO;
        };
        let clock_flags = cl.offset + position::CLOCK + clock::FLAGS;
        let nsec = activation::now_ns();
        loop {
            let old_status = a.status();
            if old_status == status::FINISHED {
                // all good, graph completed
                break;
            }
            if a.cas_status(old_status, status::TRIGGERED) {
                if old_status != status::TRIGGERED {
                    log::debug!("graph incomplete, status {old_status}");
                }
                let flags = cl.map.read_u32(clock_flags);
                cl.map
                    .write_u32(clock_flags, flags | CLOCK_FLAG_XRUN_RECOVER);
                self.process_node(nsec);
                let flags = cl.map.read_u32(clock_flags);
                cl.map
                    .write_u32(clock_flags, flags & !CLOCK_FLAG_XRUN_RECOVER);
                break;
            }
        }

        let mut reposition_owner = 0;
        let mut sync_type = check_updates(&a, &mut reposition_owner);
        let owner = [
            a.u32(offsets::SEGMENT_OWNER),
            a.u32(offsets::SEGMENT_OWNER + 4),
        ];
        let driver_id = cl.map.read_u32(cl.offset + position::CLOCK + clock::ID);
        let mut pending;
        let mut all_ready;
        loop {
            all_ready = sync_type == SYNC_CHECK;
            let update_sync = !all_ready;
            let target_sync = sync_type == SYNC_START;
            pending = 0;
            let mut min_timeout = u64::MAX;
            let mut reposition_target = None;
            {
                let s = self.state.borrow();
                for t in &s.targets {
                    let ta = &t.activation;
                    ta.set_u32(offsets::DRIVER_ID, driver_id);
                    loop {
                        ta.reset_state();
                        if ta.u32(offsets::ACTIVE_DRIVER_ID) != ta.u32(offsets::DRIVER_ID) {
                            break;
                        }
                        // inactive nodes keep their state
                        let old_status = ta.status();
                        if old_status == status::INACTIVE {
                            break;
                        }
                        // if this fails, the node might just have stopped
                        if !ta.cas_status(old_status, status::NOT_TRIGGERED) {
                            continue;
                        }
                        if ta.u32(offsets::FLAGS) & activation::flag::ASYNC == 0 {
                            pending += 1;
                        }
                        if old_status == status::TRIGGERED || old_status == status::AWAKE {
                            ta.update_xrun_stats(1, nsec / 1000, 0);
                        }
                        // this is the node with reposition info
                        if t.id == reposition_owner {
                            reposition_target = Some(ta.clone());
                        }
                        // update extra segment info if it is the owner
                        let segments = cl.offset + position::SEGMENTS;
                        if t.id == owner[0] {
                            copy_between(
                                ta,
                                offsets::SEGMENT + segment::BAR,
                                &cl.map,
                                segments + segment::BAR,
                                segment::BAR_SIZE,
                            );
                        }
                        if t.id == owner[1] {
                            copy_between(
                                ta,
                                offsets::SEGMENT + segment::VIDEO,
                                &cl.map,
                                segments + segment::VIDEO,
                                segment::VIDEO_SIZE,
                            );
                        }
                        min_timeout = min_timeout.min(ta.u64(offsets::SYNC_TIMEOUT));
                        if update_sync {
                            ta.set_bits(activation::BIT_PENDING_SYNC, target_sync);
                            ta.set_bits(activation::BIT_PENDING_NEW_POS, target_sync);
                        } else {
                            all_ready &= !ta.bits(activation::BIT_PENDING_SYNC);
                        }
                        ta.set_u64(offsets::PREV_SIGNAL_TIME, ta.u64(offsets::SIGNAL_TIME));
                        ta.set_u64(offsets::PREV_AWAKE_TIME, ta.u64(offsets::AWAKE_TIME));
                        ta.set_u64(offsets::PREV_FINISH_TIME, ta.u64(offsets::FINISH_TIME));
                        break;
                    }
                }
            }
            self.state.borrow_mut().driver_start = nsec;
            a.set_u64(offsets::SYNC_TIMEOUT, min_timeout.min(DEFAULT_SYNC_TIMEOUT));
            match reposition_target {
                Some(target) => {
                    do_reposition(&a, &cl, &target);
                    sync_type = SYNC_START;
                    reposition_owner = 0;
                }
                None => break,
            }
        }
        a.set_pending(pending);

        self.update_position(&a, &cl, all_ready);

        // move output with previous cycle
        if status_value & io::STATUS_HAVE_DATA != 0 {
            let port_added = self.state.borrow().port_added;
            if port_added {
                self.tee_process();
            }
        }
        let cycle_at = cl.offset + position::CLOCK + clock::CYCLE;
        cl.map
            .write_u32(cycle_at, cl.map.read_u32(cycle_at).wrapping_add(1));

        // now signal all the nodes we drive
        self.trigger_targets(nsec);
        0
    }

    /// `update_position`.
    fn update_position(&self, a: &Activation, cl: &IoArea, all_ready: bool) {
        let state_at = cl.offset + position::STATE;
        let mut all_ready = all_ready;
        if cl.map.read_u32(state_at) == position_state::STARTING {
            let left = a.u64(offsets::SYNC_LEFT).wrapping_sub(1);
            a.set_u64(offsets::SYNC_LEFT, left);
            if !all_ready && left == 0 {
                log::debug!("sync timeout");
                all_ready = true;
            }
            if all_ready {
                cl.map.write_u32(state_at, position_state::RUNNING);
            }
        }
        let duration = cl
            .map
            .read_u64(cl.offset + position::CLOCK + clock::DURATION);
        let mut s = self.state.borrow_mut();
        if cl.map.read_u32(state_at) == position_state::RUNNING {
            s.elapsed = s.elapsed.wrapping_add(duration);
        }
        let clock_position = cl
            .map
            .read_u64(cl.offset + position::CLOCK + clock::POSITION);
        cl.map.write_i64(
            cl.offset + position::OFFSET,
            clock_position.wrapping_sub(s.elapsed) as i64,
        );
    }
}

/// `activate_target`: an exported node does not add itself to the
/// target's required count.
fn activate_target(target: &mut Target) {
    target.active = true;
}

/// `deactivate_target`.
fn deactivate_target(async_node: bool, target: &mut Target, trigger: u64) {
    if target.active {
        if !async_node && trigger != 0 {
            // first try to resume the node, the exported node does not
            // count in required.
            target.trigger(trigger);
        }
        target.active = false;
    }
}

/// `check_updates`.
fn check_updates(a: &Activation, reposition_owner: &mut u32) -> u32 {
    let position = offsets::POSITION;
    if a.u64(position + activation::position::OFFSET) as i64 == i64::MIN {
        let clock_position = a.u64(position + clock::POSITION);
        a.set_u64(position + activation::position::OFFSET, clock_position);
    }
    let command = a.xchg_u32(offsets::COMMAND, activation::command::NONE);
    *reposition_owner = a.xchg_u32(offsets::REPOSITION_OWNER, 0);
    let mut res = SYNC_CHECK;
    match command {
        activation::command::STOP => {
            a.set_u32(
                position + activation::position::STATE,
                position_state::STOPPED,
            );
            res = SYNC_STOP;
        }
        activation::command::START => {
            a.set_u32(
                position + activation::position::STATE,
                position_state::STARTING,
            );
            let duration = a.u64(position + clock::DURATION);
            let denom = u64::from(a.u32(position + clock::RATE_DENOM));
            let cycle_ns = (duration * spa::NSEC_PER_SEC)
                .checked_div(denom)
                .unwrap_or(0);
            let left = a
                .u64(offsets::SYNC_TIMEOUT)
                .checked_div(cycle_ns)
                .unwrap_or(0);
            a.set_u64(offsets::SYNC_LEFT, left);
            res = SYNC_START;
        }
        _ => {}
    }
    res
}

/// `do_reposition`: the target's reposition request becomes segment 0.
fn do_reposition(a: &Activation, cl: &IoArea, target: &Activation) {
    let src = offsets::REPOSITION;
    let dst = cl.offset + position::SEGMENTS;
    let map = &cl.map;
    map.write_u32(dst + segment::VERSION, target.u32(src + segment::VERSION));
    map.write_u32(dst + segment::FLAGS, target.u32(src + segment::FLAGS));
    map.write_u64(dst + segment::START, target.u64(src + segment::START));
    map.write_u64(dst + segment::DURATION, target.u64(src + segment::DURATION));
    map.write_u64(dst + segment::RATE, target.u64(src + segment::RATE));
    map.write_u64(dst + segment::POSITION, target.u64(src + segment::POSITION));
    if target.u32(src + segment::BAR) & SEGMENT_BAR_FLAG_VALID != 0 {
        copy_between(
            target,
            src + segment::BAR,
            map,
            dst + segment::BAR,
            segment::BAR_SIZE,
        );
    }
    if target.u32(src + segment::VIDEO) & SEGMENT_VIDEO_FLAG_VALID != 0 {
        copy_between(
            target,
            src + segment::VIDEO,
            map,
            dst + segment::VIDEO,
            segment::VIDEO_SIZE,
        );
    }
    if map.read_u64(dst + segment::START) == 0 {
        let clock_position = map.read_u64(cl.offset + position::CLOCK + clock::POSITION);
        let offset = map.read_i64(cl.offset + position::OFFSET);
        map.write_u64(
            dst + segment::START,
            clock_position.wrapping_sub(offset as u64),
        );
    }
    let state_at = cl.offset + position::STATE;
    if map.read_u32(state_at) == position_state::RUNNING {
        map.write_u32(state_at, position_state::STARTING);
        let duration = map.read_u64(cl.offset + position::CLOCK + clock::DURATION);
        let denom = u64::from(map.read_u32(cl.offset + position::CLOCK + clock::RATE_DENOM));
        let cycle_ns = (duration * spa::NSEC_PER_SEC)
            .checked_div(denom)
            .unwrap_or(0);
        let left = a
            .u64(offsets::SYNC_TIMEOUT)
            .checked_div(cycle_ns)
            .unwrap_or(0);
        a.set_u64(offsets::SYNC_LEFT, left);
    }
}

/// Copies `len` bytes (a multiple of 4) of a struct from an activation to
/// another mapping.
fn copy_between(
    from: &Activation,
    from_offset: usize,
    to: &crate::mem::MemMap,
    to_offset: usize,
    len: usize,
) {
    for index in (0..len).step_by(4) {
        to.write_u32(to_offset + index, from.u32(from_offset + index));
    }
}
