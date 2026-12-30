// Ported from PipeWire 1.6.12 (MIT):
//   src/pipewire/extensions/client-node.h (the interface, its opcodes,
//   struct pw_client_node_buffer)
//   src/modules/module-client-node/protocol-native.c (the client side:
//   client_node_marshal_* of the methods, client_node_demarshal_* of the
//   events)
// See LICENSES/pipewire-MIT.txt.
//
// PORT: events are demarshalled into an enum the node dispatches instead
// PORT: of calling listeners from the protocol; fds are taken out of the
// PORT: message's fd list by index (an index outside it, or
// PORT: SPA_ID_INVALID, is "no fd", -1 upstream).
// PORT: get_node (method 1) is not used by the stream and not marshalled.
//
// Owner (fleet Picture and tools): unit pipewire-stream; docs/PICTURE.md section "The portal and its stream".

//! The client-node interface: the protocol between a node that lives in
//! this process and its counterpart in the daemon.

use std::os::fd::OwnedFd;

use hypertk_pipewire::{Pod, PodError, PodParser, Properties};

use crate::remote::{message, parse_dict, push_item};
use crate::spa::ID_INVALID;

/// `PW_TYPE_INTERFACE_ClientNode`.
pub const TYPE_INTERFACE_CLIENT_NODE: &str = "PipeWire:Interface:ClientNode";
/// `PW_VERSION_CLIENT_NODE`.
pub const VERSION_CLIENT_NODE: u32 = 6;
/// The factory that makes client nodes (`module-client-node`).
pub const FACTORY_CLIENT_NODE: &str = "client-node";

/// `MAX_BUFFERS`.
const MAX_BUFFERS: i32 = 64;
/// `MAX_METAS`.
const MAX_METAS: i32 = 16;
/// `MAX_DATAS`.
const MAX_DATAS: i32 = 256;

/// `PW_CLIENT_NODE_METHOD_*`.
pub mod method {
    /// `PW_CLIENT_NODE_METHOD_UPDATE`.
    pub const UPDATE: u8 = 2;
    /// `PW_CLIENT_NODE_METHOD_PORT_UPDATE`.
    pub const PORT_UPDATE: u8 = 3;
    /// `PW_CLIENT_NODE_METHOD_SET_ACTIVE`.
    pub const SET_ACTIVE: u8 = 4;
    /// `PW_CLIENT_NODE_METHOD_EVENT`.
    pub const EVENT: u8 = 5;
    /// `PW_CLIENT_NODE_METHOD_PORT_BUFFERS`.
    pub const PORT_BUFFERS: u8 = 6;
}

/// `PW_CLIENT_NODE_EVENT_*`.
pub mod event {
    /// `PW_CLIENT_NODE_EVENT_TRANSPORT`.
    pub const TRANSPORT: u8 = 0;
    /// `PW_CLIENT_NODE_EVENT_SET_PARAM`.
    pub const SET_PARAM: u8 = 1;
    /// `PW_CLIENT_NODE_EVENT_SET_IO`.
    pub const SET_IO: u8 = 2;
    /// `PW_CLIENT_NODE_EVENT_EVENT`.
    pub const EVENT: u8 = 3;
    /// `PW_CLIENT_NODE_EVENT_COMMAND`.
    pub const COMMAND: u8 = 4;
    /// `PW_CLIENT_NODE_EVENT_ADD_PORT`.
    pub const ADD_PORT: u8 = 5;
    /// `PW_CLIENT_NODE_EVENT_REMOVE_PORT`.
    pub const REMOVE_PORT: u8 = 6;
    /// `PW_CLIENT_NODE_EVENT_PORT_SET_PARAM`.
    pub const PORT_SET_PARAM: u8 = 7;
    /// `PW_CLIENT_NODE_EVENT_PORT_USE_BUFFERS`.
    pub const PORT_USE_BUFFERS: u8 = 8;
    /// `PW_CLIENT_NODE_EVENT_PORT_SET_IO`.
    pub const PORT_SET_IO: u8 = 9;
    /// `PW_CLIENT_NODE_EVENT_SET_ACTIVATION`.
    pub const SET_ACTIVATION: u8 = 10;
    /// `PW_CLIENT_NODE_EVENT_PORT_SET_MIX_INFO`.
    pub const PORT_SET_MIX_INFO: u8 = 11;
}

/// `PW_CLIENT_NODE_UPDATE_PARAMS`.
pub const UPDATE_PARAMS: u32 = 1 << 0;
/// `PW_CLIENT_NODE_UPDATE_INFO`.
pub const UPDATE_INFO: u32 = 1 << 1;
/// `PW_CLIENT_NODE_PORT_UPDATE_PARAMS`.
pub const PORT_UPDATE_PARAMS: u32 = 1 << 0;
/// `PW_CLIENT_NODE_PORT_UPDATE_INFO`.
pub const PORT_UPDATE_INFO: u32 = 1 << 1;

/// `struct spa_param_info` as it travels: id and flags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParamInfo {
    /// `enum spa_param_type`.
    pub id: u32,
    /// `SPA_PARAM_INFO_*`.
    pub flags: u32,
}

/// `struct spa_node_info`, the parts `update` sends.
#[derive(Clone, Debug, Default)]
pub struct NodeInfo {
    /// `max_input_ports`.
    pub max_input_ports: u32,
    /// `max_output_ports`.
    pub max_output_ports: u32,
    /// `SPA_NODE_CHANGE_MASK_*`.
    pub change_mask: u64,
    /// `SPA_NODE_FLAG_*`.
    pub flags: u64,
    /// The node's properties.
    pub props: Properties,
    /// The param infos.
    pub params: Vec<ParamInfo>,
}

/// `struct spa_port_info`, the parts `port_update` sends.
#[derive(Clone, Debug, Default)]
pub struct PortInfo {
    /// `SPA_PORT_CHANGE_MASK_*`.
    pub change_mask: u64,
    /// `SPA_PORT_FLAG_*`.
    pub flags: u64,
    /// `rate` as numerator and denominator.
    pub rate: (u32, u32),
    /// The port's properties.
    pub props: Properties,
    /// The param infos.
    pub params: Vec<ParamInfo>,
}

/// One `spa_data` of a buffer in `port_use_buffers`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DataDesc {
    /// `type`: a data type, or a mask of allowed types when the client
    /// allocates (`SPA_NODE_BUFFERS_FLAG_ALLOC`).
    pub data_type: u32,
    /// The memory id (`MemId`) or offset (`MemPtr`) in `data`.
    pub data_id: u32,
    /// `SPA_DATA_FLAG_*`.
    pub flags: u32,
    /// `mapoffset`.
    pub mapoffset: u32,
    /// `maxsize`.
    pub maxsize: u32,
}

/// `struct pw_client_node_buffer`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BufferDesc {
    /// The memory of the metadata and chunks.
    pub mem_id: u32,
    /// Offset in that memory.
    pub offset: u32,
    /// Size in that memory.
    pub size: u32,
    /// `(type, size)` of every `spa_meta`.
    pub metas: Vec<(u32, u32)>,
    /// The `spa_data`s.
    pub datas: Vec<DataDesc>,
}

/// One `spa_data` of a buffer in `port_buffers`.
#[derive(Debug)]
pub struct DataOut {
    /// `type`.
    pub data_type: u32,
    /// The memory, `None` for none (-1).
    pub fd: Option<OwnedFd>,
    /// `flags`.
    pub flags: u32,
    /// `mapoffset`.
    pub mapoffset: u32,
    /// `maxsize`.
    pub maxsize: u32,
}

/// The events of a client node.
#[derive(Debug)]
pub enum Event {
    /// `transport`.
    Transport {
        /// The fd the node is woken with.
        readfd: OwnedFd,
        /// The fd the node signals completion with.
        writefd: OwnedFd,
        /// The activation's memory.
        mem_id: u32,
        /// Offset of the activation.
        offset: u32,
        /// Size of the activation.
        size: u32,
    },
    /// `set_param`.
    SetParam {
        /// The param id.
        id: u32,
        /// Flags.
        flags: u32,
        /// The param, `None` to clear.
        param: Option<Pod>,
    },
    /// `set_io`.
    SetIo {
        /// `enum spa_io_type`.
        id: u32,
        /// The memory, `SPA_ID_INVALID` to clear.
        mem_id: u32,
        /// Offset.
        offset: u32,
        /// Size.
        size: u32,
    },
    /// `event`.
    Event(Pod),
    /// `command`.
    Command(Pod),
    /// `add_port`.
    AddPort {
        /// `enum spa_direction`.
        direction: u32,
        /// The port.
        port_id: u32,
    },
    /// `remove_port`.
    RemovePort {
        /// `enum spa_direction`.
        direction: u32,
        /// The port.
        port_id: u32,
    },
    /// `port_set_param`.
    PortSetParam {
        /// `enum spa_direction`.
        direction: u32,
        /// The port.
        port_id: u32,
        /// The param id.
        id: u32,
        /// Flags.
        flags: u32,
        /// The param, `None` to clear.
        param: Option<Pod>,
    },
    /// `port_use_buffers`.
    PortUseBuffers {
        /// `enum spa_direction`.
        direction: u32,
        /// The port.
        port_id: u32,
        /// The mix.
        mix_id: u32,
        /// `SPA_NODE_BUFFERS_FLAG_*`.
        flags: u32,
        /// The buffers.
        buffers: Vec<BufferDesc>,
    },
    /// `port_set_io`.
    PortSetIo {
        /// `enum spa_direction`.
        direction: u32,
        /// The port.
        port_id: u32,
        /// The mix.
        mix_id: u32,
        /// `enum spa_io_type`.
        id: u32,
        /// The memory, `SPA_ID_INVALID` to clear.
        mem_id: u32,
        /// Offset.
        offset: u32,
        /// Size.
        size: u32,
    },
    /// `set_activation`.
    SetActivation {
        /// The peer node.
        node_id: u32,
        /// Its eventfd, `None` when the peer is removed.
        signalfd: Option<OwnedFd>,
        /// Its activation's memory, `SPA_ID_INVALID` to remove.
        mem_id: u32,
        /// Offset.
        offset: u32,
        /// Size.
        size: u32,
    },
    /// `port_set_mix_info`.
    PortSetMixInfo {
        /// `enum spa_direction`.
        direction: u32,
        /// The port.
        port_id: u32,
        /// The mix.
        mix_id: u32,
        /// The peer port, `SPA_ID_INVALID` to remove the mix.
        peer_id: u32,
        /// Extra properties.
        props: Properties,
    },
}

/// The fd at `index` of the message (`pw_protocol_native_get_proxy_fd`).
fn take_fd(fds: &mut [Option<OwnedFd>], index: i64) -> Option<OwnedFd> {
    if index as u32 == ID_INVALID || index < 0 {
        return None;
    }
    fds.get_mut(index as usize).and_then(Option::take)
}

/// `SPA_POD_PodObject`: an object, or `None` for a `None` POD.
fn pod_object(parser: &mut PodParser<'_>) -> Result<Option<Pod>, PodError> {
    match parser.pod()? {
        Pod::None => Ok(None),
        pod @ Pod::Object(_) => Ok(Some(pod)),
        other => Err(PodError::UnexpectedType {
            expected: hypertk_pipewire::spa::types::OBJECT,
            found: other.type_id(),
        }),
    }
}

/// `client_node_demarshal_*` by opcode; `Ok(None)` for unknown opcodes.
pub fn demarshal(
    opcode: u8,
    body: &[u8],
    fds: &mut [Option<OwnedFd>],
) -> Result<Option<Event>, PodError> {
    let mut p = PodParser::new(body).push_struct()?;
    let invalid = |what: &str| PodError::Invalid(what.to_string());
    let parsed = match opcode {
        event::TRANSPORT => {
            let ridx = p.fd()?;
            let widx = p.fd()?;
            let mem_id = p.int()? as u32;
            let offset = p.int()? as u32;
            let size = p.int()? as u32;
            let readfd = take_fd(fds, ridx).ok_or_else(|| invalid("transport without fds"))?;
            let writefd = take_fd(fds, widx).ok_or_else(|| invalid("transport without fds"))?;
            Event::Transport {
                readfd,
                writefd,
                mem_id,
                offset,
                size,
            }
        }
        event::SET_PARAM => Event::SetParam {
            id: p.id()?,
            flags: p.int()? as u32,
            param: pod_object(&mut p)?,
        },
        event::SET_IO => Event::SetIo {
            id: p.id()?,
            mem_id: p.int()? as u32,
            offset: p.int()? as u32,
            size: p.int()? as u32,
        },
        event::EVENT => match pod_object(&mut p)? {
            Some(pod) => Event::Event(pod),
            None => return Err(invalid("event without object")),
        },
        event::COMMAND => match pod_object(&mut p)? {
            Some(pod) => Event::Command(pod),
            None => return Err(invalid("command without object")),
        },
        event::ADD_PORT => {
            let direction = p.int()? as u32;
            let port_id = p.int()? as u32;
            parse_dict(&mut p)?;
            Event::AddPort { direction, port_id }
        }
        event::REMOVE_PORT => Event::RemovePort {
            direction: p.int()? as u32,
            port_id: p.int()? as u32,
        },
        event::PORT_SET_PARAM => Event::PortSetParam {
            direction: p.int()? as u32,
            port_id: p.int()? as u32,
            id: p.id()?,
            flags: p.int()? as u32,
            param: pod_object(&mut p)?,
        },
        event::PORT_USE_BUFFERS => {
            let direction = p.int()? as u32;
            let port_id = p.int()? as u32;
            let mix_id = p.int()? as u32;
            let flags = p.int()? as u32;
            let n_buffers = p.int()?;
            if !(0..=MAX_BUFFERS).contains(&n_buffers) {
                return Err(invalid("too many buffers"));
            }
            let mut buffers = Vec::with_capacity(n_buffers as usize);
            for _ in 0..n_buffers {
                let mem_id = p.int()? as u32;
                let offset = p.int()? as u32;
                let size = p.int()? as u32;
                let n_metas = p.int()?;
                if !(0..=MAX_METAS).contains(&n_metas) {
                    return Err(invalid("too many metas"));
                }
                let mut metas = Vec::with_capacity(n_metas as usize);
                for _ in 0..n_metas {
                    let meta_type = p.id()?;
                    let meta_size = p.int()? as u32;
                    metas.push((meta_type, meta_size));
                }
                let n_datas = p.int()?;
                if !(0..=MAX_DATAS).contains(&n_datas) {
                    return Err(invalid("too many datas"));
                }
                let mut datas = Vec::with_capacity(n_datas as usize);
                for _ in 0..n_datas {
                    datas.push(DataDesc {
                        data_type: p.id()?,
                        data_id: p.int()? as u32,
                        flags: p.int()? as u32,
                        mapoffset: p.int()? as u32,
                        maxsize: p.int()? as u32,
                    });
                }
                buffers.push(BufferDesc {
                    mem_id,
                    offset,
                    size,
                    metas,
                    datas,
                });
            }
            Event::PortUseBuffers {
                direction,
                port_id,
                mix_id,
                flags,
                buffers,
            }
        }
        event::PORT_SET_IO => Event::PortSetIo {
            direction: p.int()? as u32,
            port_id: p.int()? as u32,
            mix_id: p.int()? as u32,
            id: p.id()?,
            mem_id: p.int()? as u32,
            offset: p.int()? as u32,
            size: p.int()? as u32,
        },
        event::SET_ACTIVATION => {
            let node_id = p.int()? as u32;
            let index = p.fd()?;
            let mem_id = p.int()? as u32;
            let offset = p.int()? as u32;
            let size = p.int()? as u32;
            Event::SetActivation {
                node_id,
                signalfd: take_fd(fds, index),
                mem_id,
                offset,
                size,
            }
        }
        event::PORT_SET_MIX_INFO => {
            let direction = p.int()? as u32;
            let port_id = p.int()? as u32;
            let mix_id = p.int()? as u32;
            let peer_id = p.int()? as u32;
            let props = parse_dict(&mut p)?;
            Event::PortSetMixInfo {
                direction,
                port_id,
                mix_id,
                peer_id,
                props,
            }
        }
        _ => return Ok(None),
    };
    Ok(Some(parsed))
}

/// `client_node_marshal_update`.
pub fn update(change_mask: u32, params: &[Pod], info: Option<&NodeInfo>) -> Vec<u8> {
    message(|b| {
        b.int(change_mask as i32);
        b.int(params.len() as i32);
        for param in params {
            b.pod(param);
        }
        match info {
            Some(info) => {
                let change_mask = info.change_mask
                    & (crate::spa::node::CHANGE_MASK_FLAGS
                        | crate::spa::node::CHANGE_MASK_PROPS
                        | crate::spa::node::CHANGE_MASK_PARAMS);
                let props: Vec<(&str, &str)> =
                    if change_mask & crate::spa::node::CHANGE_MASK_PROPS != 0 {
                        info.props.iter().collect()
                    } else {
                        Vec::new()
                    };
                let params: &[ParamInfo] =
                    if change_mask & crate::spa::node::CHANGE_MASK_PARAMS != 0 {
                        &info.params
                    } else {
                        &[]
                    };
                let frame = b.push_struct();
                b.int(info.max_input_ports as i32);
                b.int(info.max_output_ports as i32);
                b.long(change_mask as i64);
                b.long(info.flags as i64);
                b.int(props.len() as i32);
                for (key, value) in props {
                    push_item(b, key, value);
                }
                b.int(params.len() as i32);
                for param in params {
                    b.id(param.id);
                    b.int(param.flags as i32);
                }
                b.pop(frame);
            }
            None => b.none(),
        }
    })
}

/// `client_node_marshal_port_update`.
pub fn port_update(
    direction: u32,
    port_id: u32,
    change_mask: u32,
    params: &[Pod],
    info: Option<&PortInfo>,
) -> Vec<u8> {
    message(|b| {
        b.int(direction as i32);
        b.int(port_id as i32);
        b.int(change_mask as i32);
        b.int(params.len() as i32);
        for param in params {
            b.pod(param);
        }
        match info {
            Some(info) => {
                let change_mask = info.change_mask
                    & (crate::spa::node::PORT_CHANGE_MASK_FLAGS
                        | crate::spa::node::PORT_CHANGE_MASK_RATE
                        | crate::spa::node::PORT_CHANGE_MASK_PROPS
                        | crate::spa::node::PORT_CHANGE_MASK_PARAMS);
                let frame = b.push_struct();
                b.long(change_mask as i64);
                b.long(info.flags as i64);
                b.int(info.rate.0 as i32);
                b.int(info.rate.1 as i32);
                b.int(info.props.len() as i32);
                for (key, value) in info.props.iter() {
                    push_item(b, key, value);
                }
                b.int(info.params.len() as i32);
                for param in &info.params {
                    b.id(param.id);
                    b.int(param.flags as i32);
                }
                b.pop(frame);
            }
            None => b.none(),
        }
    })
}

/// `client_node_marshal_set_active`.
pub fn set_active(active: bool) -> Vec<u8> {
    message(|b| b.bool(active))
}

/// `client_node_marshal_event_method`.
pub fn event_method(event: &Pod) -> Vec<u8> {
    message(|b| b.pod(event))
}

/// `client_node_marshal_port_buffers`: the body and the fds it indexes.
pub fn port_buffers(
    direction: u32,
    port_id: u32,
    mix_id: u32,
    buffers: Vec<Vec<DataOut>>,
) -> (Vec<u8>, Vec<OwnedFd>) {
    let mut fds = Vec::new();
    let body = message(|b| {
        b.int(direction as i32);
        b.int(port_id as i32);
        b.int(mix_id as i32);
        b.int(buffers.len() as i32);
        for datas in buffers {
            b.int(datas.len() as i32);
            for data in datas {
                b.id(data.data_type);
                // pw_protocol_native_add_proxy_fd: SPA_IDX_INVALID for -1.
                let index = match data.fd {
                    Some(fd) => {
                        fds.push(fd);
                        (fds.len() - 1) as i64
                    }
                    None => i64::from(ID_INVALID),
                };
                b.fd(index);
                b.int(data.flags as i32);
                b.int(data.mapoffset as i32);
                b.int(data.maxsize as i32);
            }
        }
    });
    (body, fds)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transport_takes_its_fds() {
        let body = message(|b| {
            b.fd(1);
            b.fd(0);
            b.int(4);
            b.int(0);
            b.int(2312);
        });
        let first = rustix::event::eventfd(0, rustix::event::EventfdFlags::CLOEXEC).unwrap();
        let second = rustix::event::eventfd(0, rustix::event::EventfdFlags::CLOEXEC).unwrap();
        let mut fds = vec![Some(first), Some(second)];
        let event = demarshal(event::TRANSPORT, &body, &mut fds)
            .unwrap()
            .unwrap();
        assert!(matches!(
            event,
            Event::Transport {
                mem_id: 4,
                offset: 0,
                size: 2312,
                ..
            }
        ));
        assert!(fds.iter().all(Option::is_none));
    }

    #[test]
    fn set_activation_without_fd() {
        let body = message(|b| {
            b.int(42);
            b.fd(i64::from(ID_INVALID));
            b.int(ID_INVALID as i32);
            b.int(0);
            b.int(0);
        });
        let event = demarshal(event::SET_ACTIVATION, &body, &mut [])
            .unwrap()
            .unwrap();
        assert!(matches!(
            event,
            Event::SetActivation {
                node_id: 42,
                signalfd: None,
                mem_id: ID_INVALID,
                ..
            }
        ));
    }

    #[test]
    fn unknown_opcodes_are_skipped() {
        let body = message(|b| b.int(0));
        assert!(demarshal(42, &body, &mut []).unwrap().is_none());
    }

    #[test]
    fn port_buffers_indexes_fds() {
        let fd = rustix::event::eventfd(0, rustix::event::EventfdFlags::CLOEXEC).unwrap();
        let (body, fds) = port_buffers(
            1,
            0,
            ID_INVALID,
            vec![vec![
                DataOut {
                    data_type: crate::spa::data::DMA_BUF,
                    fd: Some(fd),
                    flags: crate::spa::data::FLAG_READABLE,
                    mapoffset: 0,
                    maxsize: 4096,
                },
                DataOut {
                    data_type: crate::spa::data::DMA_BUF,
                    fd: None,
                    flags: 0,
                    mapoffset: 0,
                    maxsize: 0,
                },
            ]],
        );
        assert_eq!(fds.len(), 1);
        let (pod, _) = Pod::parse(&body).unwrap();
        let fields = pod.as_struct().unwrap();
        // direction, port, mix, n_buffers, n_datas, then 5 fields per data.
        assert_eq!(fields[3], Pod::Int(1));
        assert_eq!(fields[4], Pod::Int(2));
        assert_eq!(fields[6], Pod::Fd(0));
        assert_eq!(fields[11], Pod::Fd(i64::from(ID_INVALID)));
    }
}
