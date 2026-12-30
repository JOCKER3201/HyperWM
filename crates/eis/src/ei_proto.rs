// Replaces libei 1.6.0 (MIT): src/ei-proto.h.tmpl, src/ei-proto.c.tmpl, src/brei-proto.h.tmpl.
// See LICENSES/libei-MIT.txt.
//
// The generated code lives in `$OUT_DIR/eis_proto.rs`, written by `build.rs` from
// `proto/protocol.xml`.

#![allow(clippy::module_inception, dead_code, unreachable_code)]

include!(concat!(env!("OUT_DIR"), "/eis_proto.rs"));
