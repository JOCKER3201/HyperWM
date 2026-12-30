// Replaces libei 1.6.0 (MIT): proto/ei-scanner (Python), src/ei-proto.h.tmpl,
// src/ei-proto.c.tmpl and src/brei-proto.h.tmpl (Jinja), for the libeis side.
// See LICENSES/libei-MIT.txt.
//
// Reads proto/protocol.xml (a copy of libei's wire protocol description) and
// writes `$OUT_DIR/eis_proto.rs`: per interface its descriptor, the opcodes,
// the enums, a typed `Request` decoder (what libeis receives) and one sender
// per event (what libeis emits).
//
// PORT: the generator targets the eis side only; the ei (client) templates are not ported.
// PORT: a tiny tag tokenizer replaces xml.sax, the protocol file uses nothing else.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::PathBuf;

#[derive(Debug, Default)]
struct Arg {
    name: String,
    ty: String,
    allow_null: bool,
}

#[derive(Debug, Default)]
struct Message {
    name: String,
    since: u32,
    destructor: bool,
    args: Vec<Arg>,
}

#[derive(Debug, Default)]
struct Enum {
    name: String,
    entries: Vec<(String, u32)>,
}

#[derive(Debug, Default)]
struct Interface {
    name: String,
    version: u32,
    requests: Vec<Message>,
    events: Vec<Message>,
    enums: Vec<Enum>,
}

enum Tag {
    Open(String, HashMap<String, String>),
    Close(String),
}

fn unescape(s: &str) -> String {
    s.replace("&quot;", "\"")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

fn tokenize(xml: &str) -> Vec<Tag> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find('<') {
        rest = &rest[start..];
        if let Some(r) = rest.strip_prefix("<!--") {
            let end = r.find("-->").expect("unterminated comment");
            rest = &r[end + 3..];
            continue;
        }
        if rest.starts_with("<?") {
            let end = rest.find("?>").expect("unterminated declaration");
            rest = &rest[end + 2..];
            continue;
        }
        let end = rest.find('>').expect("unterminated tag");
        let body = &rest[1..end];
        rest = &rest[end + 1..];
        if let Some(name) = body.strip_prefix('/') {
            out.push(Tag::Close(name.trim().to_string()));
            continue;
        }
        let (body, self_closing) = match body.strip_suffix('/') {
            Some(b) => (b, true),
            None => (body, false),
        };
        let body = body.trim();
        let name_end = body.find(char::is_whitespace).unwrap_or(body.len());
        let name = body[..name_end].to_string();
        let mut attrs = HashMap::new();
        let mut a = body[name_end..].trim_start();
        while !a.is_empty() {
            let eq = a.find('=').expect("attribute without value");
            let key = a[..eq].trim().to_string();
            let after = a[eq + 1..].trim_start();
            let quote = after.chars().next().expect("missing quote");
            let close = after[1..].find(quote).expect("unterminated attribute");
            attrs.insert(key, unescape(&after[1..1 + close]));
            a = after[close + 2..].trim_start();
        }
        out.push(Tag::Open(name.clone(), attrs));
        if self_closing {
            out.push(Tag::Close(name));
        }
    }
    out
}

fn parse(xml: &str) -> Vec<Interface> {
    let mut interfaces: Vec<Interface> = Vec::new();
    // The flag is true for an event, false for a request.
    let mut current_msg: Option<(bool, Message)> = None;
    let mut current_enum: Option<Enum> = None;
    for tag in tokenize(xml) {
        match tag {
            Tag::Open(name, attrs) => match name.as_str() {
                "interface" => interfaces.push(Interface {
                    name: attrs["name"].clone(),
                    version: attrs["version"].parse().unwrap(),
                    ..Default::default()
                }),
                "request" | "event" => {
                    let msg = Message {
                        name: attrs["name"].clone(),
                        since: attrs.get("since").map_or(1, |s| s.parse().unwrap()),
                        destructor: attrs.get("type").is_some_and(|t| t == "destructor"),
                        args: Vec::new(),
                    };
                    current_msg = Some((name == "event", msg));
                }
                "arg" => {
                    let arg = Arg {
                        name: attrs["name"].clone(),
                        ty: attrs["type"].clone(),
                        allow_null: attrs.get("allow-null").is_some_and(|v| v == "true"),
                    };
                    current_msg
                        .as_mut()
                        .expect("arg outside message")
                        .1
                        .args
                        .push(arg);
                }
                "enum" => {
                    current_enum = Some(Enum {
                        name: attrs["name"].clone(),
                        entries: Vec::new(),
                    })
                }
                "entry" => current_enum
                    .as_mut()
                    .expect("entry outside enum")
                    .entries
                    .push((attrs["name"].clone(), attrs["value"].parse().unwrap())),
                _ => {}
            },
            Tag::Close(name) => match name.as_str() {
                "request" | "event" => {
                    let (is_event, msg) = current_msg.take().unwrap();
                    let intf = interfaces.last_mut().unwrap();
                    if is_event {
                        intf.events.push(msg);
                    } else {
                        intf.requests.push(msg);
                    }
                }
                "enum" => interfaces
                    .last_mut()
                    .unwrap()
                    .enums
                    .push(current_enum.take().unwrap()),
                _ => {}
            },
        }
    }
    interfaces
}

fn sig_char(ty: &str) -> char {
    match ty {
        "uint32" => 'u',
        "int32" => 'i',
        "uint64" => 't',
        "int64" => 'x',
        "float" => 'f',
        "fd" => 'h',
        "new_id" => 'n',
        "object" => 'o',
        "string" => 's',
        other => panic!("unknown protocol type {other}"),
    }
}

fn signature(m: &Message) -> String {
    m.args.iter().map(|a| sig_char(&a.ty)).collect()
}

fn camel(s: &str) -> String {
    s.split('_')
        .map(|w| {
            let mut c = w.chars();
            c.next()
                .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
                .unwrap_or_default()
        })
        .collect()
}

fn upper(s: &str) -> String {
    s.to_uppercase()
}

fn rust_ident(s: &str) -> String {
    match s {
        "type" | "move" | "ref" | "box" | "mod" | "match" | "use" | "in" | "as" | "loop"
        | "virtual" => {
            format!("{s}_")
        }
        _ => s.to_string(),
    }
}

/// The Rust type for an argument as received in a request.
fn request_type(a: &Arg) -> &'static str {
    match a.ty.as_str() {
        "uint32" => "u32",
        "int32" => "i32",
        "uint64" | "new_id" | "object" => "u64",
        "int64" => "i64",
        "float" => "f32",
        "string" => "Option<String>",
        t => panic!("unsupported request argument type {t}"),
    }
}

fn value_getter(a: &Arg) -> &'static str {
    match a.ty.as_str() {
        "uint32" => "as_u32",
        "int32" => "as_i32",
        "uint64" | "new_id" | "object" => "as_u64",
        "int64" => "as_i64",
        "float" => "as_f32",
        "string" => "take_string",
        t => panic!("unsupported request argument type {t}"),
    }
}

/// The Rust parameter type of an event sender.
fn event_param_type(a: &Arg) -> String {
    match a.ty.as_str() {
        "uint32" => "u32".into(),
        "int32" => "i32".into(),
        "uint64" | "new_id" | "object" => "u64".into(),
        "int64" => "i64".into(),
        "float" => "f32".into(),
        "fd" => "BorrowedFd<'_>".into(),
        "string" if a.allow_null => "Option<&str>".into(),
        "string" => "&str".into(),
        t => panic!("unsupported event argument type {t}"),
    }
}

fn event_arg_expr(a: &Arg) -> String {
    let n = rust_ident(&a.name);
    match a.ty.as_str() {
        "uint32" => format!("Arg::U32({n})"),
        "int32" => format!("Arg::I32({n})"),
        "uint64" | "new_id" | "object" => format!("Arg::U64({n})"),
        "int64" => format!("Arg::I64({n})"),
        "float" => format!("Arg::F32({n})"),
        "fd" => format!("Arg::Fd({n})"),
        "string" if a.allow_null => format!("Arg::Str({n})"),
        "string" => format!("Arg::Str(Some({n}))"),
        t => panic!("unsupported event argument type {t}"),
    }
}

fn generate(interfaces: &[Interface]) -> String {
    let mut o = String::new();
    o.push_str(
        "// GENERATED by build.rs from proto/protocol.xml (libei 1.6.0, MIT). Do not edit.\n\n",
    );
    o.push_str("use crate::brei_shared::{Arg, Interface, Message, ProtoObject, Value};\nuse crate::libeis_client::Client;\nuse std::os::fd::BorrowedFd;\n\n");

    writeln!(
        o,
        "pub const INTERFACE_COUNT: usize = {};",
        interfaces.len()
    )
    .unwrap();
    o.push_str("pub static INTERFACES: [&Interface; INTERFACE_COUNT] = [\n");
    for i in interfaces {
        writeln!(o, "    &{}::INTERFACE,", i.name).unwrap();
    }
    o.push_str("];\n\n");

    for (index, i) in interfaces.iter().enumerate() {
        writeln!(
            o,
            "pub const {}_INTERFACE_INDEX: usize = {index};",
            upper(&i.name)
        )
        .unwrap();
        writeln!(
            o,
            "pub const {}_INTERFACE_NAME: &str = \"{}\";",
            upper(&i.name),
            i.name
        )
        .unwrap();
        writeln!(
            o,
            "#[allow(dead_code, clippy::enum_variant_names)]\npub mod {} {{",
            i.name
        )
        .unwrap();
        o.push_str("    use super::*;\n");
        writeln!(o, "    pub const NAME: &str = \"{}\";\n    pub const VERSION: u32 = {};\n    pub const INDEX: usize = {index};", i.name, i.version).unwrap();

        for e in &i.enums {
            let ename = camel(&e.name);
            writeln!(o, "    #[derive(Debug, Clone, Copy, PartialEq, Eq)]\n    pub struct {ename}(pub u32);\n    impl {ename} {{").unwrap();
            for (n, v) in &e.entries {
                writeln!(o, "        pub const {}: Self = Self({v});", upper(n)).unwrap();
            }
            o.push_str("    }\n");
        }

        o.push_str("    /// Request opcodes and the interface version that introduced them.\n    pub mod request {\n");
        for (op, m) in i.requests.iter().enumerate() {
            writeln!(
                o,
                "        pub const {}: u32 = {op};\n        pub const {}_SINCE_VERSION: u32 = {};",
                upper(&m.name),
                upper(&m.name),
                m.since
            )
            .unwrap();
        }
        o.push_str("    }\n    /// Event opcodes and the interface version that introduced them.\n    pub mod event {\n");
        for (op, m) in i.events.iter().enumerate() {
            writeln!(
                o,
                "        pub const {}: u32 = {op};\n        pub const {}_SINCE_VERSION: u32 = {};",
                upper(&m.name),
                upper(&m.name),
                m.since
            )
            .unwrap();
        }
        o.push_str("    }\n");

        o.push_str("    pub static INTERFACE: Interface = Interface {\n");
        writeln!(
            o,
            "        name: \"{}\",\n        version: {},\n        index: {index},",
            i.name, i.version
        )
        .unwrap();
        o.push_str("        requests: &[\n");
        for m in &i.requests {
            writeln!(o, "            Message {{ name: \"{}\", signature: \"{}\", since: {}, destructor: {} }},", m.name, signature(m), m.since, m.destructor).unwrap();
        }
        o.push_str("        ],\n        events: &[\n");
        for m in &i.events {
            writeln!(o, "            Message {{ name: \"{}\", signature: \"{}\", since: {}, destructor: {} }},", m.name, signature(m), m.since, m.destructor).unwrap();
        }
        o.push_str("        ],\n    };\n\n");

        // Typed requests.
        o.push_str("    #[derive(Debug, Clone, PartialEq)]\n    pub enum Request {\n");
        for m in &i.requests {
            if m.args.is_empty() {
                writeln!(o, "        {},", camel(&m.name)).unwrap();
            } else {
                write!(o, "        {} {{ ", camel(&m.name)).unwrap();
                for a in &m.args {
                    write!(o, "{}: {}, ", rust_ident(&a.name), request_type(a)).unwrap();
                }
                o.push_str("},\n");
            }
        }
        if i.requests.is_empty() {
            // An interface without requests still needs an inhabited-or-empty enum.
            o.push_str("        #[doc(hidden)]\n        Never,\n");
        }
        o.push_str("    }\n\n");
        o.push_str("    /// Builds the typed request from the demarshalled arguments.\n    pub fn decode_request(opcode: u32, args: &mut [Value]) -> Option<Request> {\n        let _ = &args;\n");
        if i.requests.is_empty() {
            o.push_str("        let _ = opcode;\n        None\n    }\n\n");
        } else {
            o.push_str("        Some(match opcode {\n");
        }
        for m in &i.requests {
            let op = upper(&m.name);
            if m.args.is_empty() {
                writeln!(
                    o,
                    "            request::{op} => Request::{},",
                    camel(&m.name)
                )
                .unwrap();
            } else {
                write!(
                    o,
                    "            request::{op} => Request::{} {{ ",
                    camel(&m.name)
                )
                .unwrap();
                for (idx, a) in m.args.iter().enumerate() {
                    write!(
                        o,
                        "{}: args[{idx}].{}(), ",
                        rust_ident(&a.name),
                        value_getter(a)
                    )
                    .unwrap();
                }
                o.push_str("},\n");
            }
        }
        if !i.requests.is_empty() {
            o.push_str("            _ => return None,\n        })\n    }\n\n");
        }

        // Event senders.
        for m in &i.events {
            write!(o, "    /// Sends the `{}.{}` event.\n    pub fn event_{}(client: &Client, obj: ProtoObject", i.name, m.name, m.name).unwrap();
            for a in &m.args {
                write!(o, ", {}: {}", rust_ident(&a.name), event_param_type(a)).unwrap();
            }
            o.push_str(") -> Result<(), rustix::io::Errno> {\n");
            writeln!(o, "        if obj.version < event::{}_SINCE_VERSION {{\n            return Err(rustix::io::Errno::NOTSUP);\n        }}", upper(&m.name)).unwrap();
            let args: Vec<String> = m.args.iter().map(event_arg_expr).collect();
            writeln!(
                o,
                "        client.send_message(obj, &INTERFACE, event::{}, &[{}])\n    }}\n",
                upper(&m.name),
                args.join(", ")
            )
            .unwrap();
        }
        o.push_str("}\n\n");
    }

    // Typed request union and dispatch table.
    o.push_str("/// A decoded request of any interface.\n#[derive(Debug, Clone, PartialEq)]\npub enum Request {\n");
    for i in interfaces {
        let plain = i.name.strip_prefix("ei_").unwrap();
        writeln!(o, "    {}({}::Request),", camel(plain), i.name).unwrap();
    }
    o.push_str("}\n\n/// Decodes a request of the interface with the given index.\npub fn decode_request(interface: usize, opcode: u32, args: &mut [Value]) -> Option<Request> {\n    match interface {\n");
    for (index, i) in interfaces.iter().enumerate() {
        let plain = i.name.strip_prefix("ei_").unwrap();
        writeln!(
            o,
            "        {index} => {}::decode_request(opcode, args).map(Request::{}),",
            i.name,
            camel(plain)
        )
        .unwrap();
    }
    o.push_str("        _ => None,\n    }\n}\n");
    o
}

fn main() {
    println!("cargo:rerun-if-changed=proto/protocol.xml");
    println!("cargo:rerun-if-changed=build.rs");
    let xml = std::fs::read_to_string("proto/protocol.xml").expect("proto/protocol.xml");
    let interfaces = parse(&xml);
    assert!(
        interfaces.len() == 13,
        "unexpected number of interfaces: {}",
        interfaces.len()
    );
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR")).join("eis_proto.rs");
    std::fs::write(out, generate(&interfaces)).expect("write generated protocol");
}
