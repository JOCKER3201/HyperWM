// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The model of a Wayland protocol: interfaces, messages, arguments and enums.
//
// Unknown argument types and missing mandatory attributes are errors with the
// file and element named. Descriptions, `bitfield`, `deprecated-since` and entry
// `since` are kept so they can become doc comments and bit operations.

use crate::Error;
use crate::names;
use crate::xml::Element;

/// The wire type of an argument.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArgType {
    Int,
    Uint,
    Fixed,
    Str,
    Object,
    NewId,
    Array,
    Fd,
}

/// An argument of a request or an event.
#[derive(Clone, Debug)]
pub struct Arg {
    /// Name, already sanitized for use as an identifier.
    pub name: String,
    pub ty: ArgType,
    /// Referenced interface (`interface` attribute).
    pub interface: Option<String>,
    /// Referenced enum (`enum` attribute): `name` or `interface.name`.
    pub enum_ref: Option<String>,
    pub allow_null: bool,
    pub summary: Option<String>,
}

impl Arg {
    /// An untyped `new_id` expands to (string, uint, new_id) on the wire.
    pub fn untyped_new_id(&self) -> bool {
        self.ty == ArgType::NewId && self.interface.is_none()
    }
}

/// A `<description>` element.
#[derive(Clone, Debug, Default)]
pub struct Description {
    pub summary: String,
    pub body: String,
}

/// A request or an event.
#[derive(Clone, Debug)]
pub struct Function {
    pub name: String,
    /// Raw `since` attribute, empty when absent (kept as a string).
    pub since: String,
    pub deprecated_since: Option<String>,
    pub destructor: bool,
    pub args: Vec<Arg>,
    pub description: Option<Description>,
}

impl Function {
    /// The libwayland signature of the message (the `since`
    /// version first, then one letter per wire argument; `?` marks nullable
    /// arguments, an untyped `new_id` expands to `sun`).
    pub fn signature(&self) -> String {
        let mut s = self.since.clone();
        for a in &self.args {
            match a.ty {
                ArgType::Int => s.push('i'),
                ArgType::NewId => {
                    if a.interface.is_none() {
                        s.push_str("su");
                    }
                    s.push('n');
                }
                ArgType::Uint => s.push('u'),
                ArgType::Fixed => s.push('f'),
                ArgType::Str => s.push_str(if a.allow_null { "?s" } else { "s" }),
                ArgType::Object => {
                    if a.allow_null {
                        s.push('?');
                    }
                    s.push('o');
                }
                ArgType::Array => s.push('a'),
                ArgType::Fd => s.push('h'),
            }
        }
        s
    }

    /// The interface of every wire argument of the signature, `None` where
    /// the argument has no interface (an untyped `new_id` gives three).
    pub fn type_interfaces(&self) -> Vec<Option<&str>> {
        let mut types = Vec::new();
        for a in &self.args {
            if a.untyped_new_id() {
                types.extend([None, None, None]);
            } else {
                types.push(a.interface.as_deref());
            }
        }
        types
    }
}

/// One entry of an enum.
#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub value: u32,
    pub summary: Option<String>,
    pub since: Option<String>,
    pub deprecated_since: Option<String>,
}

/// An enum of an interface.
#[derive(Clone, Debug)]
pub struct EnumDef {
    /// The name as written in the XML.
    pub name: String,
    /// Name of the generated type (`WlOutputTransform`).
    pub type_name: String,
    pub bitfield: bool,
    pub entries: Vec<Entry>,
    pub description: Option<Description>,
}

/// An interface of a protocol.
#[derive(Clone, Debug)]
pub struct Interface {
    pub name: String,
    pub version: u32,
    pub requests: Vec<Function>,
    pub events: Vec<Function>,
    pub enums: Vec<EnumDef>,
    pub description: Option<Description>,
}

/// A parsed protocol file.
#[derive(Clone, Debug)]
pub struct Protocol {
    /// `name` attribute of `<protocol>`.
    pub name: String,
    /// File name without directory (`wayland.xml`).
    pub file_name: String,
    /// Module name derived from the file stem.
    pub module: String,
    pub copyright: String,
    pub interfaces: Vec<Interface>,
    /// Enums declared directly under `<protocol>`.
    pub enums: Vec<EnumDef>,
}

impl Protocol {
    pub fn interface(&self, name: &str) -> Option<&Interface> {
        self.interfaces.iter().find(|i| i.name == name)
    }
}

fn required<'a>(element: &'a Element, attr: &str, file: &str) -> Result<&'a str, Error> {
    element.attr(attr).ok_or_else(|| {
        Error::protocol(
            file,
            format!("<{}> without a \"{attr}\" attribute", element.name),
        )
    })
}

fn parse_number(text: &str) -> Option<u32> {
    let text = text.trim();
    if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        return u32::from_str_radix(hex, 16).ok();
    }
    if let Some(negative) = text.strip_prefix('-') {
        return negative.parse::<i32>().ok().map(|v| (-v) as u32);
    }
    text.parse::<u32>().ok()
}

fn parse_description(element: &Element) -> Option<Description> {
    element.child("description").map(|d| Description {
        summary: d.attr("summary").unwrap_or_default().trim().to_owned(),
        body: d.text.clone(),
    })
}

fn parse_enum(element: &Element, scope: &str, file: &str) -> Result<EnumDef, Error> {
    let name = required(element, "name", file)?.to_owned();
    let mut entries = Vec::new();
    for entry in element.children_named("entry") {
        let entry_name = required(entry, "name", file)?;
        let value_text = required(entry, "value", file)?;
        let value = parse_number(value_text).ok_or_else(|| {
            Error::protocol(
                file,
                format!("entry \"{entry_name}\" has the invalid value \"{value_text}\""),
            )
        })?;
        entries.push(Entry {
            name: entry_name.to_owned(),
            value,
            summary: entry.attr("summary").map(str::to_owned),
            since: entry.attr("since").map(str::to_owned),
            deprecated_since: entry.attr("deprecated-since").map(str::to_owned),
        });
    }
    Ok(EnumDef {
        type_name: names::pascal(&format!("{scope}_{name}")),
        name,
        bitfield: element.attr("bitfield") == Some("true"),
        entries,
        description: parse_description(element),
    })
}

fn parse_arg(element: &Element, owner: &str, file: &str) -> Result<Arg, Error> {
    let name = required(element, "name", file)?;
    let ty_text = required(element, "type", file)?;
    let ty = match ty_text {
        "int" => ArgType::Int,
        "uint" => ArgType::Uint,
        "fixed" => ArgType::Fixed,
        "string" => ArgType::Str,
        "object" => ArgType::Object,
        "new_id" => ArgType::NewId,
        "array" => ArgType::Array,
        "fd" => ArgType::Fd,
        other => {
            return Err(Error::protocol(
                file,
                format!("unknown argument type \"{other}\" in {owner}.{name}"),
            ));
        }
    };
    Ok(Arg {
        name: names::sanitize(name),
        ty,
        interface: element
            .attr("interface")
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        enum_ref: element
            .attr("enum")
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        allow_null: element.attr("allow-null") == Some("true"),
        summary: element.attr("summary").map(str::to_owned),
    })
}

fn parse_function(element: &Element, owner: &str, file: &str) -> Result<Function, Error> {
    let name = required(element, "name", file)?.to_owned();
    let qualified = format!("{owner}.{name}");
    let mut args = Vec::new();
    for arg in element.children_named("arg") {
        args.push(parse_arg(arg, &qualified, file)?);
    }
    Ok(Function {
        name,
        since: element.attr("since").unwrap_or_default().to_owned(),
        deprecated_since: element.attr("deprecated-since").map(str::to_owned),
        destructor: element.attr("type") == Some("destructor"),
        args,
        description: parse_description(element),
    })
}

/// `parseXML`: builds a [`Protocol`] from the document root.
pub fn parse_protocol(root: &Element, file_name: &str, module: &str) -> Result<Protocol, Error> {
    if root.name != "protocol" {
        return Err(Error::protocol(
            file_name,
            format!("root element is <{}>, not <protocol>", root.name),
        ));
    }
    let name = required(root, "name", file_name)?.to_owned();

    let mut enums = Vec::new();
    for e in root.children_named("enum") {
        enums.push(parse_enum(e, &name, file_name)?);
    }

    let mut interfaces = Vec::new();
    for iface in root.children_named("interface") {
        let iface_name = required(iface, "name", file_name)?.to_owned();
        let version_text = required(iface, "version", file_name)?;
        let version = version_text.trim().parse::<u32>().map_err(|_| {
            Error::protocol(
                file_name,
                format!("interface {iface_name} has the invalid version \"{version_text}\""),
            )
        })?;

        let mut interface_enums = Vec::new();
        for e in iface.children_named("enum") {
            interface_enums.push(parse_enum(e, &iface_name, file_name)?);
        }
        let mut requests = Vec::new();
        for r in iface.children_named("request") {
            requests.push(parse_function(r, &iface_name, file_name)?);
        }
        let mut events = Vec::new();
        for ev in iface.children_named("event") {
            events.push(parse_function(ev, &iface_name, file_name)?);
        }
        interfaces.push(Interface {
            name: iface_name,
            version,
            requests,
            events,
            enums: interface_enums,
            description: parse_description(iface),
        });
    }

    Ok(Protocol {
        name,
        file_name: file_name.to_owned(),
        module: module.to_owned(),
        copyright: root
            .child("copyright")
            .map(|c| c.text.clone())
            .unwrap_or_default(),
        interfaces,
        enums,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xml;

    #[test]
    fn parses_a_small_protocol() {
        let source = r#"<protocol name="demo">
  <copyright>Copyright X</copyright>
  <enum name="top"><entry name="a" value="0x10"/></enum>
  <interface name="demo_thing" version="3">
    <enum name="flags" bitfield="true"><entry name="x" value="1" since="2"/></enum>
    <request name="move" type="destructor" since="2">
      <arg name="id" type="new_id"/>
      <arg name="s" type="string" allow-null="true"/>
    </request>
    <event name="ev"><arg name="u" type="uint" enum="flags"/></event>
  </interface>
</protocol>"#;
        let root = xml::parse(source, "demo.xml").unwrap();
        let protocol = parse_protocol(&root, "demo.xml", "demo").unwrap();
        assert_eq!(protocol.enums[0].type_name, "DemoTop");
        assert_eq!(protocol.enums[0].entries[0].value, 16);
        let iface = protocol.interface("demo_thing").unwrap();
        assert_eq!(iface.version, 3);
        assert!(iface.enums[0].bitfield);
        assert_eq!(iface.enums[0].type_name, "DemoThingFlags");
        let request = &iface.requests[0];
        assert!(request.destructor);
        assert_eq!(request.since, "2");
        assert!(request.args[0].untyped_new_id());
        assert!(request.args[1].allow_null);
        assert_eq!(iface.events[0].args[0].enum_ref.as_deref(), Some("flags"));
    }

    #[test]
    fn signatures_follow_libwayland() {
        let source = r#"<protocol name="p"><interface name="wl_registry" version="1">
            <request name="bind"><arg name="name" type="uint"/><arg name="id" type="new_id"/></request>
            <request name="m" since="3"><arg name="a" type="object" interface="x" allow-null="true"/>
              <arg name="b" type="string"/><arg name="c" type="array"/><arg name="d" type="fd"/>
              <arg name="e" type="fixed"/><arg name="f" type="new_id" interface="y"/></request>
            </interface></protocol>"#;
        let root = xml::parse(source, "p.xml").unwrap();
        let protocol = parse_protocol(&root, "p.xml", "p").unwrap();
        let requests = &protocol.interface("wl_registry").unwrap().requests;
        assert_eq!(requests[0].signature(), "usun");
        assert_eq!(requests[0].type_interfaces(), [None, None, None, None]);
        assert_eq!(requests[1].signature(), "3?osahfn");
        assert_eq!(requests[1].type_interfaces()[0], Some("x"));
        assert_eq!(requests[1].type_interfaces()[5], Some("y"));
    }

    #[test]
    fn unknown_argument_type_is_an_error() {
        let source = r#"<protocol name="p"><interface name="i" version="1">
            <request name="r"><arg name="a" type="bogus"/></request></interface></protocol>"#;
        let root = xml::parse(source, "p.xml").unwrap();
        let err = parse_protocol(&root, "p.xml", "p").unwrap_err();
        assert!(err.to_string().contains("bogus"));
    }
}
