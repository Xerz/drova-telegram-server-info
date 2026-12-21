use crate::metadata::{MAX_BYTES, Result};
use roxmltree::{Document, Node};

pub(crate) fn xml(body: &[u8]) -> Result<Document<'_>> {
    if body.len() > MAX_BYTES {
        return Err("response_too_large");
    }
    let text = std::str::from_utf8(body).map_err(|_| "invalid_xml")?;
    let upper = text.to_ascii_uppercase();
    if upper.contains("<!DOCTYPE") || upper.contains("<!ENTITY") || text.contains('\0') {
        return Err("unsafe_xml");
    }
    Document::parse(text).map_err(|_| "invalid_xml")
}

pub(crate) fn child<'a, 'i>(root: Node<'a, 'i>, name: &str) -> Result<Option<Node<'a, 'i>>> {
    let mut matches = root.children().filter(|n| n.tag_name() == name.into());
    let node = matches.next();
    if matches.next().is_some() {
        return Err("ambiguous_xml_field");
    }
    Ok(node)
}

pub(crate) fn optional<'a>(root: Node<'a, '_>, name: &str) -> Result<&'a str> {
    let Some(node) = child(root, name)? else {
        return Ok("");
    };
    let text = node.text().unwrap_or_default().trim();
    if node.children().any(|n| !n.is_text())
        || text.chars().count() > 100
        || text.bytes().any(|b| b < 32)
    {
        return Err("invalid_xml_field");
    }
    Ok(text)
}

pub(crate) fn required<'a>(root: Node<'a, '_>, name: &str) -> Result<&'a str> {
    match optional(root, name)? {
        "" => Err("invalid_xml_field"),
        value => Ok(value),
    }
}

pub(crate) fn numeric_version(value: &str) -> bool {
    value
        .split('.')
        .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
}

pub(crate) fn hex_digest(value: &str, len: usize) -> bool {
    value.len() == len && value.bytes().all(|b| b.is_ascii_hexdigit())
}
