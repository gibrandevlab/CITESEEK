// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use quick_xml::Reader;
use quick_xml::events::Event;

use crate::errors::AppError;

#[derive(Debug, Clone)]
pub enum XmlContent {
    Text(String),
    Child(XmlNode),
}

/// Minimal ordered XML tree used by the arXiv and PubMed parsers. Element and
/// attribute names are stored as local names (namespace prefixes removed).
#[derive(Debug, Clone, Default)]
pub struct XmlNode {
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub content: Vec<XmlContent>,
}

impl XmlNode {
    fn push_text(&mut self, text: &str) {
        if let Some(XmlContent::Text(last)) = self.content.last_mut() {
            last.push_str(text);
        } else {
            self.content.push(XmlContent::Text(text.to_string()));
        }
    }

    fn push_child(&mut self, node: XmlNode) {
        self.content.push(XmlContent::Child(node));
    }

    pub fn children(&self) -> impl Iterator<Item = &XmlNode> {
        self.content.iter().filter_map(|item| match item {
            XmlContent::Child(node) => Some(node),
            XmlContent::Text(_) => None,
        })
    }

    pub fn child(&self, name: &str) -> Option<&XmlNode> {
        self.children().find(|child| child.name == name)
    }

    pub fn find_all(&self, name: &str) -> Vec<&XmlNode> {
        let mut found = Vec::new();
        collect_named(self, name, &mut found);
        found
    }

    pub fn attr(&self, key: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.as_str())
    }

    /// Text of this node and its descendants in document order, with
    /// whitespace collapsed.
    pub fn text_content(&self) -> String {
        let mut raw = String::new();
        collect_text(self, &mut raw);
        raw.split_whitespace().collect::<Vec<_>>().join(" ")
    }
}

fn collect_named<'a>(node: &'a XmlNode, name: &str, found: &mut Vec<&'a XmlNode>) {
    for child in node.children() {
        if child.name == name {
            found.push(child);
        }
        collect_named(child, name, found);
    }
}

fn collect_text(node: &XmlNode, out: &mut String) {
    for item in &node.content {
        match item {
            XmlContent::Text(text) => out.push_str(text),
            XmlContent::Child(child) => collect_text(child, out),
        }
    }
}

fn local_name(raw: &str) -> String {
    raw.rsplit(':').next().unwrap_or(raw).to_string()
}

fn decode_text(raw: &str) -> String {
    quick_xml::escape::unescape(raw)
        .map(|value| value.into_owned())
        .unwrap_or_else(|_| raw.to_string())
}

fn resolve_reference(name: &str) -> String {
    match name {
        "amp" => "&".to_string(),
        "lt" => "<".to_string(),
        "gt" => ">".to_string(),
        "quot" => "\"".to_string(),
        "apos" => "'".to_string(),
        other => {
            if let Some(hex) = other.strip_prefix("#x").or_else(|| other.strip_prefix("#X")) {
                return u32::from_str_radix(hex, 16)
                    .ok()
                    .and_then(char::from_u32)
                    .map(|ch| ch.to_string())
                    .unwrap_or_default();
            }
            if let Some(decimal) = other.strip_prefix('#') {
                return decimal
                    .parse::<u32>()
                    .ok()
                    .and_then(char::from_u32)
                    .map(|ch| ch.to_string())
                    .unwrap_or_default();
            }
            String::new()
        }
    }
}

/// Parse an XML document into a forest of nodes. DTD/DOCTYPE declarations are
/// skipped; malformed XML returns `AppError::InvalidResponse`.
pub fn parse(xml: &str) -> Result<Vec<XmlNode>, AppError> {
    let mut reader = Reader::from_str(xml);
    let mut stack: Vec<XmlNode> = Vec::new();
    let mut roots: Vec<XmlNode> = Vec::new();
    loop {
        match reader.read_event() {
            Ok(Event::Start(start)) => {
                let name = local_name(start.name().as_ref());
                let attrs = read_attrs(&start)?;
                stack.push(XmlNode {
                    name,
                    attrs,
                    content: Vec::new(),
                });
            }
            Ok(Event::Empty(empty)) => {
                let name = local_name(empty.name().as_ref());
                let attrs = read_attrs(&empty)?;
                let node = XmlNode {
                    name,
                    attrs,
                    content: Vec::new(),
                };
                attach(&mut stack, &mut roots, node);
            }
            Ok(Event::Text(text)) => {
                if let Some(node) = stack.last_mut() {
                    let raw = text.into_inner();
                    node.push_text(&decode_text(&raw));
                }
            }
            Ok(Event::CData(text)) => {
                if let Some(node) = stack.last_mut() {
                    node.push_text(&text.into_inner());
                }
            }
            Ok(Event::GeneralRef(reference)) => {
                if let Some(node) = stack.last_mut() {
                    let name = reference.into_inner();
                    node.push_text(&resolve_reference(&name));
                }
            }
            Ok(Event::End(_)) => {
                if let Some(node) = stack.pop() {
                    attach(&mut stack, &mut roots, node);
                }
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(err) => {
                return Err(AppError::InvalidResponse(format!("XML tidak valid: {err}")));
            }
        }
    }
    Ok(roots)
}

fn read_attrs(
    start: &quick_xml::events::BytesStart<'_>,
) -> Result<Vec<(String, String)>, AppError> {
    let mut attrs = Vec::new();
    for attr in start.attributes() {
        let attr = attr
            .map_err(|err| AppError::InvalidResponse(format!("atribut XML tidak valid: {err}")))?;
        let key = local_name(attr.key.as_ref());
        let value = attr
            .normalized_value(quick_xml::XmlVersion::Implicit1_0)
            .map_err(|err| AppError::InvalidResponse(format!("nilai atribut XML tidak valid: {err}")))?
            .into_owned();
        attrs.push((key, value));
    }
    Ok(attrs)
}

fn attach(stack: &mut [XmlNode], roots: &mut Vec<XmlNode>, node: XmlNode) {
    if let Some(parent) = stack.last_mut() {
        parent.push_child(node);
    } else {
        roots.push(node);
    }
}

/// Find the first top-level node with this name.
pub fn root<'a>(nodes: &'a [XmlNode], name: &str) -> Option<&'a XmlNode> {
    nodes.iter().find(|node| node.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_nested_namespaced_xml_and_entities() {
        let xml = r#"<?xml version="1.0"?>
            <feed xmlns="http://www.w3.org/2005/Atom">
              <entry>
                <title>A &amp; B</title>
                <arxiv:doi>10.1/x</arxiv:doi>
                <link title="pdf" href="https://example.org/p.pdf"/>
                <author><name>Ana</name></author>
              </entry>
            </feed>"#;
        let roots = parse(xml).unwrap();
        let feed = root(&roots, "feed").unwrap();
        let entry = feed.child("entry").unwrap();
        assert_eq!(entry.child("title").unwrap().text_content(), "A & B");
        assert_eq!(entry.child("doi").unwrap().text_content(), "10.1/x");
        let link = entry.child("link").unwrap();
        assert_eq!(link.attr("title"), Some("pdf"));
        assert_eq!(
            entry.child("author").unwrap().child("name").unwrap().text_content(),
            "Ana"
        );
    }

    #[test]
    fn mixed_content_keeps_document_order() {
        let roots = parse("<title>Kafein <i>dan</i> memori</title>").unwrap();
        assert_eq!(roots[0].text_content(), "Kafein dan memori");
    }

    #[test]
    fn malformed_xml_is_rejected() {
        assert!(parse("<a><b></a>").is_err());
    }
}
