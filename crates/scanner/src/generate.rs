// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The code generator: one Rust module per protocol; the output shape is the one
// of docs/API.md sections 7 to 9. The runtime behavior of a wrapper (constructor,
// destroy notification, destructor, dispatch) lives in `WrapperBase` of the
// runtime crate.
//
// Request handlers of enum-typed `int` arguments receive the enum newtype too
// (docs/API.md shows `set_buffer_transform` that way).
// `send_<event>_raw` is emitted only for events whose typed variant differs from
// it.
// Object arguments of server requests stay `&Resource`; typed wrappers are for
// events only.

use crate::generator::{ALLOWED_LINTS, Side};
use crate::model::{Arg, ArgType, Description, EnumDef, Function, Interface, Protocol};
use crate::{Error, names};

/// What one generation needs to know about its surroundings.
pub(crate) struct Ctx<'a> {
    pub side: Side,
    pub runtime: &'a str,
    pub utils: &'a str,
    pub core: &'a [String],
    pub inner_allow: bool,
    pub protocols: &'a [Protocol],
    pub current: usize,
    pub externs: &'a [(String, Protocol)],
    pub fallback: Option<&'a str>,
}

impl Ctx<'_> {
    fn protocol(&self) -> &Protocol {
        &self.protocols[self.current]
    }

    /// Interfaces the server core implements: no tables are emitted for them.
    fn is_core(&self, name: &str) -> bool {
        self.side == Side::Server && self.core.iter().any(|c| c == name)
    }

    /// Whether a wrapper type exists for the interface. The core dispatches
    /// `wl_display` and `wl_registry` itself; `wl_callback` keeps a wrapper
    /// because the compositor creates frame callbacks with it.
    fn has_wrapper(&self, name: &str) -> bool {
        !(self.is_core(name) && name != "wl_callback")
    }

    fn wrapper_name(&self, name: &str) -> String {
        match self.side {
            Side::Server => names::server_wrapper(name),
            Side::Client => names::client_wrapper(name),
        }
    }

    /// Path prefix (`""`, `super::wayland::`, `crate::wayland::`) in front of
    /// the items of an interface.
    fn prefix(&self, interface: &str) -> Result<String, Error> {
        if self.protocol().interface(interface).is_some() {
            return Ok(String::new());
        }
        for (i, p) in self.protocols.iter().enumerate() {
            if i != self.current && p.interface(interface).is_some() {
                return Ok(format!("super::{}::", p.module));
            }
        }
        for (path, p) in self.externs {
            if p.interface(interface).is_some() {
                return Ok(format!("{path}::"));
            }
        }
        if let Some(fallback) = self.fallback {
            return Ok(format!("{fallback}::"));
        }
        Err(Error::UnresolvedInterface {
            file: self.protocol().file_name.clone(),
            interface: interface.to_owned(),
        })
    }

    fn table_path(&self, interface: &str) -> Result<String, Error> {
        Ok(format!(
            "{}{}",
            self.prefix(interface)?,
            names::table_name(interface)
        ))
    }

    /// Wrapper type of an interface when one exists and can be named.
    fn wrapper_path(&self, interface: &str) -> Option<String> {
        if !self.has_wrapper(interface) {
            return None;
        }
        let prefix = self.prefix(interface).ok()?;
        Some(format!("{prefix}{}", self.wrapper_name(interface)))
    }

    /// Type of the enum an argument refers to, when it can be named.
    fn enum_type(&self, interface: &str, reference: &str) -> Option<String> {
        let (iface, name) = match reference.split_once('.') {
            Some((i, n)) => (Some(i), n),
            None => (None, reference),
        };
        let find = |protocol: &Protocol, prefix: &str, iface: Option<&str>| -> Option<String> {
            let enums: &[EnumDef] = match iface {
                Some(i) => &protocol.interface(i)?.enums,
                None => &protocol.interface(interface)?.enums,
            };
            let found = enums.iter().find(|e| e.name == name).or_else(|| {
                if iface.is_none() {
                    protocol.enums.iter().find(|e| e.name == name)
                } else {
                    None
                }
            })?;
            Some(format!("{prefix}{}", found.type_name))
        };
        match iface {
            None => {
                let current = self.protocol();
                find(current, "", None).or_else(|| {
                    current
                        .enums
                        .iter()
                        .find(|e| e.name == name)
                        .map(|e| e.type_name.clone())
                })
            }
            Some(i) => {
                if let Some(found) = find(self.protocol(), "", Some(i)) {
                    return Some(found);
                }
                for (idx, p) in self.protocols.iter().enumerate() {
                    if idx != self.current
                        && let Some(found) = find(p, &format!("super::{}::", p.module), Some(i))
                    {
                        return Some(found);
                    }
                }
                self.externs
                    .iter()
                    .find_map(|(path, p)| find(p, &format!("{path}::"), Some(i)))
            }
        }
    }
}

// ------------------------------------------------------------------ output

#[derive(Default)]
struct Out {
    buf: String,
}

impl Out {
    fn l(&mut self, depth: usize, text: impl AsRef<str>) {
        let text = text.as_ref();
        if !text.is_empty() {
            for _ in 0..depth {
                self.buf.push_str("    ");
            }
            self.buf.push_str(text);
        }
        self.buf.push('\n');
    }

    fn blank(&mut self) {
        self.buf.push('\n');
    }

    /// Doc comment from a summary, notes and a free text body. The body goes
    /// into a `text` code block so that nothing in it is read as markup or
    /// compiled as a doctest.
    fn doc(&mut self, depth: usize, summary: &str, notes: &[String], body: &str) {
        let mut lines: Vec<String> = Vec::new();
        let summary = summary.split_whitespace().collect::<Vec<_>>().join(" ");
        if !summary.is_empty() {
            lines.push(summary.replace('[', "\\[").replace(']', "\\]"));
        }
        if !notes.is_empty() {
            if !lines.is_empty() {
                lines.push(String::new());
            }
            lines.extend(notes.iter().cloned());
        }
        let body_lines: Vec<String> = body
            .lines()
            .map(|l| l.replace('\t', " ").trim().replace("```", "'''"))
            .collect();
        let first = body_lines.iter().position(|l| !l.is_empty());
        let last = body_lines.iter().rposition(|l| !l.is_empty());
        if let (Some(first), Some(last)) = (first, last) {
            if !lines.is_empty() {
                lines.push(String::new());
            }
            lines.push("```text".to_owned());
            lines.extend(body_lines[first..=last].iter().cloned());
            lines.push("```".to_owned());
        }
        for line in lines {
            if line.is_empty() {
                self.l(depth, "///");
            } else {
                self.l(depth, format!("/// {line}"));
            }
        }
    }

    fn doc_description(
        &mut self,
        depth: usize,
        description: Option<&Description>,
        fallback: &str,
        notes: &[String],
    ) {
        match description {
            Some(d) => self.doc(
                depth,
                if d.summary.is_empty() {
                    fallback
                } else {
                    &d.summary
                },
                notes,
                &d.body,
            ),
            None => self.doc(depth, fallback, notes, ""),
        }
    }
}

fn version_notes(since: Option<&str>, deprecated: Option<&str>) -> Vec<String> {
    let mut notes = Vec::new();
    if let Some(since) = since.filter(|s| !s.is_empty()) {
        notes.push(format!("Since version {since}."));
    }
    if let Some(deprecated) = deprecated.filter(|s| !s.is_empty()) {
        notes.push(format!("Deprecated since version {deprecated}."));
    }
    notes
}

// ------------------------------------------------------------ shared pieces

/// The `types` entries of a message: one per signature argument.
fn message_types(ctx: &Ctx<'_>, f: &Function) -> Result<Vec<String>, Error> {
    f.type_interfaces()
        .into_iter()
        .map(|interface| match interface {
            Some(interface) => Ok(format!("Some(&{})", ctx.table_path(interface)?)),
            None => Ok("None".to_owned()),
        })
        .collect()
}

fn message_row(ctx: &Ctx<'_>, f: &Function) -> Result<String, Error> {
    Ok(format!(
        "Message {{ name: \"{}\", signature: \"{}\", types: &[{}] }},",
        f.name,
        f.signature(),
        message_types(ctx, f)?.join(", ")
    ))
}

fn header(ctx: &Ctx<'_>, out: &mut Out) {
    let protocol = ctx.protocol();
    let side = match ctx.side {
        Side::Server => "server",
        Side::Client => "client",
    };
    out.l(
        0,
        format!(
            "// Generated by hyperwm-scanner {} from {} ({side} side). Do not edit.",
            env!("CARGO_PKG_VERSION"),
            protocol.file_name
        ),
    );
    out.l(0, format!("// {}", protocol.name));
    let copyright: Vec<&str> = protocol.copyright.lines().map(str::trim_end).collect();
    let first = copyright.iter().position(|l| !l.trim().is_empty());
    let last = copyright.iter().rposition(|l| !l.trim().is_empty());
    if let (Some(first), Some(last)) = (first, last) {
        out.l(0, "//");
        out.l(0, "// This protocol's authors' copyright notice is:");
        out.l(0, "//");
        for line in &copyright[first..=last] {
            if line.trim().is_empty() {
                out.l(0, "//");
            } else {
                out.l(0, format!("// {}", line.replace('\t', "    ")));
            }
        }
    }
    out.blank();
    if ctx.inner_allow {
        out.l(0, format!("#![allow({ALLOWED_LINTS})]"));
        out.blank();
    }
}

fn imports(ctx: &Ctx<'_>, out: &mut Out) {
    let rt = ctx.runtime;
    let (module, base, extra) = match ctx.side {
        Side::Server => (
            "wrapper",
            "HandlerSlot, Wrapper, WrapperBase",
            "Args, Client, Fixed, Interface, Message, RawArgument, Resource",
        ),
        Side::Client => (
            "proxy",
            "HandlerSlot, ProxyBase, ProxyWrapper",
            "Args, Fixed, Interface, Message, Proxy, RawArgument",
        ),
    };
    let lines = [
        format!("use {rt}::{{{extra}}};"),
        format!("use {rt}::{module}::{{{base}}};"),
        format!(
            "use {}::memory::{{Object, Sp, make_shared_cyclic}};",
            ctx.utils
        ),
        "use std::os::fd::{AsRawFd, BorrowedFd, OwnedFd};".to_owned(),
        "use std::rc::Rc;".to_owned(),
    ];
    for line in lines {
        out.l(0, "#[allow(unused_imports)]");
        out.l(0, line);
    }
    out.blank();
}

fn enum_block(out: &mut Out, e: &EnumDef, scope_doc: &str) {
    let notes = vec![format!("Enum `{}` of {scope_doc}.", e.name)];
    out.doc_description(0, e.description.as_ref(), "", &notes);
    out.l(0, "#[repr(transparent)]");
    out.l(0, "#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]");
    out.l(0, format!("pub struct {}(pub u32);", e.type_name));
    out.blank();
    out.l(0, format!("impl {} {{", e.type_name));
    for entry in &e.entries {
        let mut notes = version_notes(entry.since.as_deref(), entry.deprecated_since.as_deref());
        if entry.summary.is_none() && notes.is_empty() {
            notes.clear();
        }
        out.doc(1, entry.summary.as_deref().unwrap_or_default(), &notes, "");
        out.l(
            1,
            format!(
                "pub const {}: Self = Self({});",
                names::entry_const(&entry.name),
                entry.value
            ),
        );
    }
    if e.bitfield {
        out.blank();
        out.l(1, "/// Whether every bit of `other` is set in `self`.");
        out.l(1, "pub const fn contains(self, other: Self) -> bool {");
        out.l(2, "self.0 & other.0 == other.0");
        out.l(1, "}");
    }
    out.l(0, "}");
    out.blank();
    out.l(0, format!("impl From<{}> for u32 {{", e.type_name));
    out.l(1, format!("fn from(value: {}) -> Self {{", e.type_name));
    out.l(2, "value.0");
    out.l(1, "}");
    out.l(0, "}");
    out.blank();
    if e.bitfield {
        let t = &e.type_name;
        for (tr, method, op) in [("BitOr", "bitor", "|"), ("BitAnd", "bitand", "&")] {
            out.l(0, format!("impl std::ops::{tr} for {t} {{"));
            out.l(1, format!("type Output = {t};"));
            out.blank();
            out.l(1, format!("fn {method}(self, rhs: {t}) -> {t} {{"));
            out.l(2, format!("{t}(self.0 {op} rhs.0)"));
            out.l(1, "}");
            out.l(0, "}");
            out.blank();
        }
        out.l(0, format!("impl std::ops::BitOrAssign for {t} {{"));
        out.l(1, format!("fn bitor_assign(&mut self, rhs: {t}) {{"));
        out.l(2, "self.0 |= rhs.0;");
        out.l(1, "}");
        out.l(0, "}");
        out.blank();
    }
}

fn table_block(ctx: &Ctx<'_>, out: &mut Out, iface: &Interface) -> Result<(), Error> {
    out.l(0, format!("/// Interface table of `{}`.", iface.name));
    out.l(
        0,
        format!(
            "pub static {}: Interface = Interface {{",
            names::table_name(&iface.name)
        ),
    );
    out.l(1, format!("name: \"{}\",", iface.name));
    out.l(1, format!("version: {},", iface.version));
    for (field, list) in [("requests", &iface.requests), ("events", &iface.events)] {
        if list.is_empty() {
            out.l(1, format!("{field}: &[],"));
        } else {
            out.l(1, format!("{field}: &["));
            for f in list {
                out.l(2, message_row(ctx, f)?);
            }
            out.l(1, "],");
        }
    }
    out.l(0, "};");
    out.blank();
    Ok(())
}

// ------------------------------------------------------- argument handling

/// An incoming argument: the statements that read it from `args`, the types
/// of the handler parameters it adds and the expressions passed on.
struct Incoming {
    stmts: Vec<String>,
    types: Vec<String>,
    exprs: Vec<String>,
}

fn arg_enum(ctx: &Ctx<'_>, iface: &str, a: &Arg) -> Option<String> {
    match a.ty {
        ArgType::Int | ArgType::Uint => a.enum_ref.as_deref().and_then(|r| ctx.enum_type(iface, r)),
        _ => None,
    }
}

fn incoming(ctx: &Ctx<'_>, iface: &str, a: &Arg) -> Incoming {
    let n = &a.name;
    let one = |stmt: String, ty: &str, expr: String| Incoming {
        stmts: vec![stmt],
        types: vec![ty.to_owned()],
        exprs: vec![expr],
    };
    let en = arg_enum(ctx, iface, a);
    match (a.ty, ctx.side) {
        (ArgType::Int, _) => match en {
            Some(e) => one(format!("let {n} = {e}(args.int() as u32);"), &e, n.clone()),
            None => one(format!("let {n} = args.int();"), "i32", n.clone()),
        },
        (ArgType::Uint, _) => match en {
            Some(e) => one(format!("let {n} = {e}(args.uint());"), &e, n.clone()),
            None => one(format!("let {n} = args.uint();"), "u32", n.clone()),
        },
        (ArgType::Fixed, _) => one(format!("let {n} = args.fixed();"), "Fixed", n.clone()),
        (ArgType::Str, _) if a.allow_null => one(
            format!("let {n} = args.string();"),
            "Option<&str>",
            format!("{n}.as_deref()"),
        ),
        (ArgType::Str, _) => one(
            format!("let Some({n}) = args.string() else {{ return }};"),
            "&str",
            format!("&{n}"),
        ),
        (ArgType::Object, Side::Server) if a.allow_null => one(
            format!("let {n} = args.object();"),
            "Option<&Resource>",
            format!("{n}.as_ref()"),
        ),
        (ArgType::Object, Side::Server) => one(
            format!("let Some({n}) = args.object() else {{ return }};"),
            "&Resource",
            format!("&{n}"),
        ),
        (ArgType::Object, Side::Client) => one(
            format!("let {n} = args.object();"),
            "Option<&Proxy>",
            format!("{n}.as_ref()"),
        ),
        (ArgType::NewId, Side::Server) if a.untyped_new_id() => Incoming {
            stmts: vec![
                format!("let {n}_interface = args.string().unwrap_or_default();"),
                format!("let {n}_version = args.uint();"),
                format!("let {n} = args.new_id();"),
            ],
            types: vec!["&str".to_owned(), "u32".to_owned(), "u32".to_owned()],
            exprs: vec![format!("&{n}_interface"), format!("{n}_version"), n.clone()],
        },
        (ArgType::NewId, Side::Server) => {
            one(format!("let {n} = args.new_id();"), "u32", n.clone())
        }
        (ArgType::NewId, Side::Client) => one(
            format!("let Some({n}) = args.new_id() else {{ return }};"),
            "&Proxy",
            format!("&{n}"),
        ),
        (ArgType::Array, _) => one(format!("let {n} = args.array();"), "&[u8]", format!("&{n}")),
        (ArgType::Fd, _) => one(format!("let {n} = args.fd();"), "OwnedFd", n.clone()),
    }
}

/// An outgoing argument: the parameters of the send method and the wire
/// arguments they produce.
struct Outgoing {
    params: Vec<String>,
    raws: Vec<String>,
}

/// `typed` selects the wrapper types for object arguments over `&Resource`
/// (`&Proxy` on the client side).
fn outgoing(
    ctx: &Ctx<'_>,
    owner: &str,
    iface: &str,
    a: &Arg,
    typed: bool,
) -> Result<Outgoing, Error> {
    let n = &a.name;
    let one = |param: String, raw: String| Outgoing {
        params: vec![param],
        raws: vec![raw],
    };
    let en = arg_enum(ctx, iface, a);
    let wrapper = a
        .interface
        .as_deref()
        .and_then(|i| ctx.wrapper_path(i))
        .filter(|_| typed);
    let object_raw = |kind: &str| -> (String, String) {
        // (parameter type, expression of the id) for object-like arguments.
        match (ctx.side, &wrapper, a.allow_null) {
            (Side::Server, Some(w), false) => (
                format!("&{w}"),
                format!("RawArgument::{kind}(WrapperBase::<{owner}>::object_id(Some({n})))"),
            ),
            (Side::Server, Some(w), true) => (
                format!("Option<&{w}>"),
                format!("RawArgument::{kind}(WrapperBase::<{owner}>::object_id({n}))"),
            ),
            (Side::Server, None, false) => (
                "&Resource".to_owned(),
                format!("RawArgument::{kind}({n}.id())"),
            ),
            (Side::Server, None, true) => (
                "Option<&Resource>".to_owned(),
                format!("RawArgument::{kind}({n}.map_or(0, |r| r.id()))"),
            ),
            (Side::Client, Some(w), false) => (
                format!("&{w}"),
                format!("RawArgument::{kind}({n}.proxy().map_or(0, |p| p.id()))"),
            ),
            (Side::Client, Some(w), true) => (
                format!("Option<&{w}>"),
                format!("RawArgument::{kind}({n}.and_then(|w| w.proxy()).map_or(0, |p| p.id()))"),
            ),
            (Side::Client, None, false) => (
                "&Proxy".to_owned(),
                format!("RawArgument::{kind}({n}.id())"),
            ),
            (Side::Client, None, true) => (
                "Option<&Proxy>".to_owned(),
                format!("RawArgument::{kind}({n}.map_or(0, |p| p.id()))"),
            ),
        }
    };
    Ok(match a.ty {
        ArgType::Int => match en {
            Some(e) => one(
                format!("{n}: {e}"),
                format!("RawArgument::Int({n}.0 as i32)"),
            ),
            None => one(format!("{n}: i32"), format!("RawArgument::Int({n})")),
        },
        ArgType::Uint => match en {
            Some(e) => one(format!("{n}: {e}"), format!("RawArgument::Uint({n}.0)")),
            None => one(format!("{n}: u32"), format!("RawArgument::Uint({n})")),
        },
        ArgType::Fixed => one(format!("{n}: Fixed"), format!("RawArgument::Fixed({n})")),
        ArgType::Str if a.allow_null => one(
            format!("{n}: Option<&str>"),
            format!("RawArgument::Str({n}.map(str::to_owned))"),
        ),
        ArgType::Str => one(
            format!("{n}: &str"),
            format!("RawArgument::Str(Some({n}.to_owned()))"),
        ),
        ArgType::Object => {
            let (ty, raw) = object_raw("Object");
            one(format!("{n}: {ty}"), raw)
        }
        ArgType::NewId if ctx.side == Side::Server => {
            if a.untyped_new_id() {
                return Err(Error::protocol(
                    &ctx.protocol().file_name,
                    format!(
                        "event argument {iface}.{n}: a new_id without an interface is not supported in events"
                    ),
                ));
            }
            let (ty, raw) = object_raw("NewId");
            one(format!("{n}: {ty}"), raw)
        }
        // Client: a new_id is never a parameter, `send_*` handles it.
        ArgType::NewId => Outgoing {
            params: Vec::new(),
            raws: vec!["RawArgument::NewId(0)".to_owned()],
        },
        ArgType::Array => one(
            format!("{n}: &[u8]"),
            format!("RawArgument::Array({n}.to_vec())"),
        ),
        ArgType::Fd => one(
            format!("{n}: BorrowedFd<'_>"),
            format!("RawArgument::Fd({n}.as_raw_fd())"),
        ),
    })
}

fn check_setter_names(ctx: &Ctx<'_>, iface: &Interface, list: &[Function]) -> Result<(), Error> {
    for f in list {
        if f.name == "data" || f.name == "on_destroy" {
            return Err(Error::protocol(
                &ctx.protocol().file_name,
                format!(
                    "{}.{}: the setter name collides with a method of the wrapper",
                    iface.name, f.name
                ),
            ));
        }
    }
    Ok(())
}

fn handler_type(wrapper: &str, types: &[String]) -> String {
    let mut s = format!("dyn Fn(&{wrapper}");
    for t in types {
        s.push_str(", ");
        s.push_str(t);
    }
    s.push(')');
    s
}

fn impl_fn(wrapper: &str, types: &[String]) -> String {
    handler_type(wrapper, types).replacen("dyn ", "impl ", 1)
}

/// The dispatch function: reads each message's arguments and calls the
/// handler slot.
fn dispatch_fn(ctx: &Ctx<'_>, out: &mut Out, iface: &Interface, list: &[Function], slots: &str) {
    let any_args = list.iter().any(|f| !f.args.is_empty());
    let (opcode, args) = if list.is_empty() {
        ("_opcode", "_args")
    } else if any_args {
        ("opcode", "mut args")
    } else {
        ("opcode", "_args")
    };
    out.l(
        1,
        format!("fn dispatch(&self, {opcode}: u16, {args}: Args) {{"),
    );
    let single = list.len() == 1;
    for (i, f) in list.iter().enumerate() {
        let incomings: Vec<Incoming> = f
            .args
            .iter()
            .map(|a| incoming(ctx, &iface.name, a))
            .collect();
        let field = names::sanitize(&f.name);
        let exprs: Vec<String> = incomings
            .iter()
            .flat_map(|a| a.exprs.iter().cloned())
            .collect();
        let call = if exprs.is_empty() {
            "h(self)".to_owned()
        } else {
            format!("h(self, {})", exprs.join(", "))
        };
        // A lone message needs no `match` (clippy::single_match, collapsible_if).
        let depth = if single {
            out.l(2, format!("if opcode != {i} {{"));
            out.l(3, "return;");
            out.l(2, "}");
            2
        } else {
            if i == 0 {
                out.l(2, "match opcode {");
            }
            out.l(3, format!("{i} => {{"));
            4
        };
        for stmt in incomings.iter().flat_map(|a| a.stmts.iter()) {
            out.l(depth, stmt);
        }
        out.l(
            depth,
            format!("if let Some(h) = self.{slots}.{field}.get() {{"),
        );
        out.l(depth + 1, call);
        out.l(depth, "}");
        if !single {
            out.l(3, "}");
        }
    }
    if list.len() > 1 {
        out.l(3, "_ => {}");
        out.l(2, "}");
    }
    out.l(1, "}");
}

fn slots_struct(
    ctx: &Ctx<'_>,
    out: &mut Out,
    iface: &Interface,
    name: &str,
    wrapper: &str,
    list: &[Function],
) {
    out.l(0, "#[derive(Default)]");
    out.l(0, format!("struct {name} {{"));
    for f in list {
        let types: Vec<String> = f
            .args
            .iter()
            .flat_map(|a| incoming(ctx, &iface.name, a).types)
            .collect();
        out.l(
            1,
            format!(
                "{}: HandlerSlot<{}>,",
                names::sanitize(&f.name),
                handler_type(wrapper, &types)
            ),
        );
    }
    out.l(0, "}");
    out.blank();
}

fn setters(
    ctx: &Ctx<'_>,
    out: &mut Out,
    iface: &Interface,
    wrapper: &str,
    slots: &str,
    list: &[Function],
) {
    for (i, f) in list.iter().enumerate() {
        if i > 0 {
            out.blank();
        }
        let types: Vec<String> = f
            .args
            .iter()
            .flat_map(|a| incoming(ctx, &iface.name, a).types)
            .collect();
        let notes = version_notes(Some(&f.since), f.deprecated_since.as_deref());
        out.doc_description(
            1,
            f.description.as_ref(),
            &format!("Handler for the `{}` message.", f.name),
            &notes,
        );
        out.l(
            1,
            format!(
                "pub fn set_{}(&self, h: {} + 'static) {{",
                f.name,
                impl_fn(wrapper, &types)
            ),
        );
        out.l(
            2,
            format!(
                "self.{slots}.{}.set(Some(Rc::new(h)));",
                names::sanitize(&f.name)
            ),
        );
        out.l(1, "}");
    }
}

// -------------------------------------------------------------- server side

fn server_interface(ctx: &Ctx<'_>, out: &mut Out, iface: &Interface) -> Result<(), Error> {
    check_setter_names(ctx, iface, &iface.requests)?;
    let w = names::server_wrapper(&iface.name);
    let table = names::table_name(&iface.name);
    let slots = format!("{w}Requests");

    out.l(0, format!("// {}", "-".repeat(70)));
    out.l(0, format!("// {}", iface.name));
    out.l(0, format!("// {}", "-".repeat(70)));
    out.blank();

    if !ctx.is_core(&iface.name) {
        table_block(ctx, out, iface)?;
    }
    slots_struct(ctx, out, iface, &slots, &w, &iface.requests);

    out.doc_description(
        0,
        iface.description.as_ref(),
        &format!("Wrapper of the `{}` resource.", iface.name),
        &[],
    );
    out.l(0, format!("pub struct {w} {{"));
    out.l(1, format!("base: WrapperBase<{w}>,"));
    out.l(1, format!("requests: {slots},"));
    out.l(0, "}");
    out.blank();

    out.l(0, format!("impl Wrapper for {w} {{"));
    out.l(
        1,
        format!("const INTERFACE: &'static Interface = &{table};"),
    );
    out.blank();
    out.l(1, "fn base(&self) -> &WrapperBase<Self> {");
    out.l(2, "&self.base");
    out.l(1, "}");
    out.blank();
    dispatch_fn(ctx, out, iface, &iface.requests, "requests");
    out.l(0, "}");
    out.blank();

    out.l(0, format!("impl Object for {w} {{"));
    out.l(1, "fn destructor(&self) {");
    out.l(2, "self.base.destructor()");
    out.l(1, "}");
    out.l(0, "}");
    out.blank();

    out.l(0, format!("impl {w} {{"));
    out.l(
        1,
        format!("pub fn new(client: &Client, version: u32, id: u32) -> Sp<{w}> {{"),
    );
    out.l(2, format!("make_shared_cyclic(|this| {w} {{"));
    out.l(3, "base: WrapperBase::new(this, client, version, id),");
    out.l(3, "requests: Default::default(),");
    out.l(2, "})");
    out.l(1, "}");
    out.blank();
    out.l(
        1,
        format!("pub fn from_resource(resource: &Resource) -> Sp<{w}> {{"),
    );
    out.l(2, "WrapperBase::from_resource(resource)");
    out.l(1, "}");
    out.blank();
    out.l(
        1,
        "/// Sets a listener for when this resource is _being_ destroyed.",
    );
    out.l(
        1,
        format!("pub fn set_on_destroy(&self, h: impl Fn(&{w}) + 'static) {{"),
    );
    out.l(2, "self.base.set_on_destroy(h);");
    out.l(1, "}");
    out.blank();
    out.l(1, "pub fn set_data<T: 'static>(&self, data: T) {");
    out.l(2, "self.base.set_data(data);");
    out.l(1, "}");
    out.blank();
    out.l(1, "pub fn data<T: Clone + 'static>(&self) -> Option<T> {");
    out.l(2, "self.base.data()");
    out.l(1, "}");
    out.blank();
    out.l(1, "pub fn resource(&self) -> Option<Resource> {");
    out.l(2, "self.base.resource()");
    out.l(1, "}");
    out.blank();
    out.l(1, "pub fn client(&self) -> Client {");
    out.l(2, "self.base.client()");
    out.l(1, "}");
    out.blank();
    out.l(1, "pub fn version(&self) -> u32 {");
    out.l(2, "self.base.version()");
    out.l(1, "}");
    out.blank();
    out.l(
        1,
        "pub fn error(&self, code: impl Into<u32>, message: &str) {",
    );
    out.l(2, "self.base.error(code, message);");
    out.l(1, "}");
    out.blank();
    out.l(1, "pub fn no_memory(&self) {");
    out.l(2, "self.base.no_memory();");
    out.l(1, "}");
    out.blank();
    out.l(1, "// --------------- Requests --------------- //");
    out.blank();
    setters(ctx, out, iface, &w, "requests", &iface.requests);
    out.blank();
    out.l(1, "// --------------- Events --------------- //");
    for (opcode, ev) in iface.events.iter().enumerate() {
        out.blank();
        let mut parts = Vec::new();
        for a in &ev.args {
            parts.push(outgoing(ctx, &w, &iface.name, a, true)?);
        }
        let params: Vec<String> = parts
            .iter()
            .flat_map(|p| p.params.iter().cloned())
            .collect();
        let raws: Vec<String> = parts.iter().flat_map(|p| p.raws.iter().cloned()).collect();
        let notes = version_notes(Some(&ev.since), ev.deprecated_since.as_deref());
        out.doc_description(
            1,
            ev.description.as_ref(),
            &format!("Sends the `{}` event.", ev.name),
            &notes,
        );
        send_event(out, &ev.name, "", opcode, &params, &raws);

        let has_typed_object = ev.args.iter().any(|a| {
            matches!(a.ty, ArgType::Object | ArgType::NewId)
                && a.interface
                    .as_deref()
                    .and_then(|i| ctx.wrapper_path(i))
                    .is_some()
        });
        if has_typed_object {
            let mut raw_parts = Vec::new();
            for a in &ev.args {
                raw_parts.push(outgoing(ctx, &w, &iface.name, a, false)?);
            }
            let params: Vec<String> = raw_parts
                .iter()
                .flat_map(|p| p.params.iter().cloned())
                .collect();
            let raws: Vec<String> = raw_parts
                .iter()
                .flat_map(|p| p.raws.iter().cloned())
                .collect();
            out.blank();
            out.doc(
                1,
                &format!(
                    "Sends the `{}` event with plain resources instead of wrappers.",
                    ev.name
                ),
                &[],
                "",
            );
            send_event(out, &ev.name, "_raw", opcode, &params, &raws);
        }
    }
    out.l(0, "}");
    out.blank();
    Ok(())
}

fn send_event(
    out: &mut Out,
    name: &str,
    suffix: &str,
    opcode: usize,
    params: &[String],
    raws: &[String],
) {
    let mut sig = String::from("&self");
    for p in params {
        sig.push_str(", ");
        sig.push_str(p);
    }
    out.l(1, format!("pub fn send_{name}{suffix}({sig}) {{"));
    if raws.is_empty() {
        out.l(2, format!("self.base.post({opcode}, Vec::new());"));
    } else {
        out.l(
            2,
            format!("self.base.post({opcode}, vec![{}]);", raws.join(", ")),
        );
    }
    out.l(1, "}");
}

// -------------------------------------------------------------- client side

fn client_interface(ctx: &Ctx<'_>, out: &mut Out, iface: &Interface) -> Result<(), Error> {
    check_setter_names(ctx, iface, &iface.events)?;
    let w = names::client_wrapper(&iface.name);
    let table = names::table_name(&iface.name);
    let slots = format!("{w}Events");

    out.l(0, format!("// {}", "-".repeat(70)));
    out.l(0, format!("// {}", iface.name));
    out.l(0, format!("// {}", "-".repeat(70)));
    out.blank();

    table_block(ctx, out, iface)?;
    slots_struct(ctx, out, iface, &slots, &w, &iface.events);

    out.doc_description(
        0,
        iface.description.as_ref(),
        &format!("Wrapper of the `{}` proxy.", iface.name),
        &[],
    );
    out.l(0, format!("pub struct {w} {{"));
    out.l(1, format!("base: ProxyBase<{w}>,"));
    out.l(1, format!("events: {slots},"));
    out.l(0, "}");
    out.blank();

    out.l(0, format!("impl ProxyWrapper for {w} {{"));
    out.l(
        1,
        format!("const INTERFACE: &'static Interface = &{table};"),
    );
    out.blank();
    out.l(1, "fn base(&self) -> &ProxyBase<Self> {");
    out.l(2, "&self.base");
    out.l(1, "}");
    out.blank();
    dispatch_fn(ctx, out, iface, &iface.events, "events");
    out.l(0, "}");
    out.blank();

    // The destructor sends the first destructor request without arguments,
    // otherwise it destroys the proxy.
    let destructor = iface
        .requests
        .iter()
        .find(|r| r.destructor && r.args.is_empty());
    out.l(0, format!("impl Object for {w} {{"));
    out.l(1, "fn destructor(&self) {");
    out.l(2, "if !self.base.is_destroyed() {");
    match destructor {
        Some(d) => out.l(3, format!("self.send_{}();", d.name)),
        None => out.l(3, "self.base.destroy_proxy();"),
    }
    out.l(2, "}");
    out.l(1, "}");
    out.l(0, "}");
    out.blank();

    out.l(0, format!("impl {w} {{"));
    out.l(1, format!("pub fn new(proxy: Proxy) -> Sp<{w}> {{"));
    out.l(2, format!("make_shared_cyclic(|this| {w} {{"));
    out.l(3, "base: ProxyBase::new(this, proxy),");
    out.l(3, "events: Default::default(),");
    out.l(2, "})");
    out.l(1, "}");
    out.blank();
    out.l(1, "pub fn set_data<T: 'static>(&self, data: T) {");
    out.l(2, "self.base.set_data(data);");
    out.l(1, "}");
    out.blank();
    out.l(1, "pub fn data<T: Clone + 'static>(&self) -> Option<T> {");
    out.l(2, "self.base.data()");
    out.l(1, "}");
    out.blank();
    out.l(1, "pub fn proxy(&self) -> Option<Proxy> {");
    out.l(2, "self.base.proxy()");
    out.l(1, "}");
    out.blank();
    out.l(1, "/// The raw proxy, as `proxy()`.");
    out.l(1, "pub fn resource(&self) -> Option<Proxy> {");
    out.l(2, "self.base.proxy()");
    out.l(1, "}");
    out.blank();
    out.l(1, "pub fn version(&self) -> u32 {");
    out.l(2, "self.base.version()");
    out.l(1, "}");
    out.blank();
    out.l(1, "// --------------- Events (incoming) --------------- //");
    out.blank();
    setters(ctx, out, iface, &w, "events", &iface.events);
    out.blank();
    out.l(
        1,
        "// --------------- Requests (outgoing) --------------- //",
    );
    for (opcode, rq) in iface.requests.iter().enumerate() {
        out.blank();
        let mut params: Vec<String> = Vec::new();
        let mut raws: Vec<String> = Vec::new();
        let mut new_interface: Option<String> = None;
        let mut untyped = false;
        for a in &rq.args {
            if a.ty == ArgType::NewId {
                match &a.interface {
                    Some(i) => {
                        new_interface = Some(format!("Some(&{})", ctx.table_path(i)?));
                        raws.push("RawArgument::NewId(0)".to_owned());
                    }
                    None => {
                        untyped = true;
                        params.push("interface: &'static Interface".to_owned());
                        params.push("version: u32".to_owned());
                        raws.push("RawArgument::Str(Some(interface.name.to_owned()))".to_owned());
                        raws.push("RawArgument::Uint(version)".to_owned());
                        raws.push("RawArgument::NewId(0)".to_owned());
                    }
                }
                continue;
            }
            let part = outgoing(ctx, &w, &iface.name, a, true)?;
            params.extend(part.params);
            raws.extend(part.raws);
        }
        let notes = version_notes(Some(&rq.since), rq.deprecated_since.as_deref());
        out.doc_description(
            1,
            rq.description.as_ref(),
            &format!("Sends the `{}` request.", rq.name),
            &notes,
        );
        let mut sig = String::from("&self");
        for p in &params {
            sig.push_str(", ");
            sig.push_str(p);
        }
        let list = if raws.is_empty() {
            "Vec::new()".to_owned()
        } else {
            format!("vec![{}]", raws.join(", "))
        };
        if let Some(new_interface) = new_interface.as_deref().or(if untyped {
            Some("Some(interface)")
        } else {
            None
        }) {
            let version = if untyped { "Some(version)" } else { "None" };
            out.l(
                1,
                format!("pub fn send_{}({sig}) -> Option<Proxy> {{", rq.name),
            );
            out.l(
                2,
                format!("self.base.send_new({opcode}, {list}, {new_interface}, {version})"),
            );
            out.l(1, "}");
        } else if rq.destructor {
            out.l(1, format!("pub fn send_{}({sig}) {{", rq.name));
            out.l(2, format!("self.base.send_destructor({opcode}, {list});"));
            out.l(1, "}");
        } else {
            out.l(1, format!("pub fn send_{}({sig}) {{", rq.name));
            out.l(2, format!("self.base.send({opcode}, {list});"));
            out.l(1, "}");
        }
    }
    out.l(0, "}");
    out.blank();
    Ok(())
}

// -------------------------------------------------------------------- entry

/// Generates the module of the current protocol.
pub(crate) fn module(ctx: &Ctx<'_>) -> Result<String, Error> {
    let protocol = ctx.protocol();
    let mut out = Out::default();
    header(ctx, &mut out);
    imports(ctx, &mut out);

    for e in &protocol.enums {
        enum_block(&mut out, e, &format!("protocol `{}`", protocol.name));
    }
    for iface in &protocol.interfaces {
        for e in &iface.enums {
            enum_block(&mut out, e, &format!("interface `{}`", iface.name));
        }
    }

    if ctx.side == Side::Server {
        let reexported: Vec<String> = protocol
            .interfaces
            .iter()
            .filter(|i| ctx.is_core(&i.name))
            .map(|i| names::table_name(&i.name))
            .collect();
        if !reexported.is_empty() {
            out.l(
                0,
                "// The server core implements these interfaces itself and owns their tables.",
            );
            out.l(
                0,
                format!(
                    "pub use {}::protocol::{{{}}};",
                    ctx.runtime,
                    reexported.join(", ")
                ),
            );
            out.blank();
        }
    }

    for iface in &protocol.interfaces {
        match ctx.side {
            Side::Server => {
                if ctx.has_wrapper(&iface.name) {
                    server_interface(ctx, &mut out, iface)?;
                }
            }
            Side::Client => client_interface(ctx, &mut out, iface)?,
        }
    }

    let mut text = out.buf;
    while text.ends_with("\n\n") {
        text.pop();
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doc_comments_cannot_inject_markup() {
        let mut out = Out::default();
        out.doc(
            0,
            "a [link] and\ttabs",
            &["Since version 2.".to_owned()],
            "\n    indented code\n\n```\nfenced\n```\n",
        );
        assert_eq!(
            out.buf,
            "/// a \\[link\\] and tabs\n///\n/// Since version 2.\n///\n/// ```text\n/// indented code\n///\n/// \'\'\'\n/// fenced\n/// \'\'\'\n/// ```\n"
        );
    }

    #[test]
    fn empty_docs_emit_nothing() {
        let mut out = Out::default();
        out.doc(1, "  ", &[], " \n ");
        assert!(out.buf.is_empty());
    }
}
