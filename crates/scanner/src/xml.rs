// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// A minimal element tree on top of quick-xml: elements, attributes and the text
// directly inside an element.

use quick_xml::Reader;
use quick_xml::XmlVersion;
use quick_xml::events::{BytesStart, Event};

use crate::Error;

/// An XML element with its attributes, child elements and own text.
#[derive(Debug, Default, Clone)]
pub struct Element {
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<Element>,
    /// All character data directly inside this element, concatenated.
    pub text: String,
}

impl Element {
    /// Value of an attribute (`None` when absent).
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    /// Child elements with the given tag (in document order).
    pub fn children_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Element> + 'a {
        self.children.iter().filter(move |c| c.name == name)
    }

    /// First child element with the given tag (`None` when absent).
    pub fn child(&self, name: &str) -> Option<&Element> {
        self.children.iter().find(|c| c.name == name)
    }
}

fn open(start: &BytesStart<'_>, file: &str) -> Result<Element, Error> {
    let name = String::from_utf8_lossy(start.name().as_ref()).into_owned();
    let mut element = Element {
        name,
        ..Element::default()
    };
    for attr in start.attributes() {
        let attr = attr.map_err(|e| Error::xml(file, e))?;
        let key = String::from_utf8_lossy(attr.key.as_ref()).into_owned();
        let value = attr
            .normalized_value(XmlVersion::Implicit1_0)
            .map_err(|e| Error::xml(file, e))?
            .into_owned();
        element.attrs.push((key, value));
    }
    Ok(element)
}

/// Parses a document and returns its root element.
pub fn parse(source: &str, file: &str) -> Result<Element, Error> {
    let mut reader = Reader::from_str(source);
    let mut stack: Vec<Element> = Vec::new();
    let mut root: Option<Element> = None;

    loop {
        let event = reader.read_event().map_err(|e| Error::xml(file, e))?;
        match event {
            Event::Start(start) => stack.push(open(&start, file)?),
            Event::Empty(start) => {
                let element = open(&start, file)?;
                match stack.last_mut() {
                    Some(parent) => parent.children.push(element),
                    None => root = Some(element),
                }
            }
            Event::End(_) => {
                let element = stack
                    .pop()
                    .ok_or_else(|| Error::xml(file, "unbalanced end tag"))?;
                match stack.last_mut() {
                    Some(parent) => parent.children.push(element),
                    None => root = Some(element),
                }
            }
            Event::Text(text) => {
                if let Some(top) = stack.last_mut() {
                    let text = text.decode().map_err(|e| Error::xml(file, e))?;
                    top.text.push_str(&text);
                }
            }
            Event::CData(data) => {
                if let Some(top) = stack.last_mut() {
                    let text = data.decode().map_err(|e| Error::xml(file, e))?;
                    top.text.push_str(&text);
                }
            }
            Event::GeneralRef(reference) => {
                if let Some(top) = stack.last_mut() {
                    if let Some(c) = reference
                        .resolve_char_ref()
                        .map_err(|e| Error::xml(file, e))?
                    {
                        top.text.push(c);
                    } else {
                        let name = reference.decode().map_err(|e| Error::xml(file, e))?;
                        match name.as_ref() {
                            "lt" => top.text.push('<'),
                            "gt" => top.text.push('>'),
                            "amp" => top.text.push('&'),
                            "apos" => top.text.push('\''),
                            "quot" => top.text.push('"'),
                            other => {
                                return Err(Error::xml(file, format!("unknown entity &{other};")));
                            }
                        }
                    }
                }
            }
            Event::Eof => break,
            Event::Decl(_) | Event::PI(_) | Event::Comment(_) | Event::DocType(_) => {}
        }
    }

    if !stack.is_empty() {
        return Err(Error::xml(file, "unexpected end of document"));
    }
    root.ok_or_else(|| Error::xml(file, "empty document"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_attributes_text_and_entities() {
        let root = parse(
            "<?xml version=\"1.0\"?><a x=\"1&amp;2\"><b/><c>t &lt;&#65;&gt;</c><!-- c --></a>",
            "t.xml",
        )
        .unwrap();
        assert_eq!(root.attr("x"), Some("1&2"));
        assert_eq!(root.children.len(), 2);
        assert_eq!(root.child("c").unwrap().text, "t <A>");
    }

    #[test]
    fn rejects_broken_documents() {
        assert!(parse("<a><b></a>", "t.xml").is_err());
        assert!(parse("", "t.xml").is_err());
    }
}
