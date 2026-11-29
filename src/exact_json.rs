//! Reading member JSON without losing a number (bd-0ml).
//!
//! `serde_json` reads a number with a fraction or an exponent, or an integer too large for 64
//! bits, as a 64-bit float. That rounds it, and a number beyond the float range fails the whole
//! document. [`Node`] keeps every number as the text the document wrote; [`exact_decimal`] is
//! where that text is read as a number.
//!
//! No `serde_json` feature is turned on for this: `arbitrary_precision` and `raw_value` both
//! change what some documents mean to every reader of a `serde_json::Value`.

use std::collections::BTreeMap;

use cmdrvl_core::exact_decimal::ExactDecimal;
use serde::de::IgnoredAny;
use serde_json::Value;

/// How deeply arrays and objects may nest: as deeply as `serde_json` reads.
const MAX_DEPTH: usize = 127;

/// One JSON value, with each number as written.
#[derive(Debug)]
pub(crate) enum Node<'a> {
    Object(BTreeMap<String, Node<'a>>),
    Array(Vec<Node<'a>>),
    Number(&'a str),
    /// A string, `true`, `false` or `null`.
    Other(Value),
}

impl<'a> Node<'a> {
    pub(crate) fn get(&self, key: &str) -> Option<&Node<'a>> {
        match self {
            Node::Object(members) => members.get(key),
            _ => None,
        }
    }

    /// The same document as a `Value`, for checks of its shape. A number beyond the float
    /// range stands as the largest float of its sign, so print numbers from the `Node` only.
    fn shape(&self) -> Option<Value> {
        Some(match self {
            Node::Object(members) => Value::Object(
                members
                    .iter()
                    .map(|(name, member)| Some((name.clone(), member.shape()?)))
                    .collect::<Option<_>>()?,
            ),
            Node::Array(items) => {
                Value::Array(items.iter().map(Node::shape).collect::<Option<_>>()?)
            }
            Node::Number(token) => serde_json::from_str(token).unwrap_or_else(|_| {
                Value::from(if token.starts_with('-') {
                    f64::MIN
                } else {
                    f64::MAX
                })
            }),
            Node::Other(value) => value.clone(),
        })
    }
}

/// Parse a whole JSON document. `None` if it is not one, or nests deeper than [`MAX_DEPTH`].
pub(crate) fn parse(text: &str) -> Option<Node<'_>> {
    // `serde_json` checks the grammar, without converting any number. What follows can then
    // find where each value ends without checking it again.
    serde_json::from_str::<IgnoredAny>(text).ok()?;
    let mut reader = Reader { text, at: 0 };
    reader.value(0)
}

/// What `serde_json::from_str` gives, and where it fails only because a number is beyond the
/// float range, the document's shape.
pub(crate) fn from_str(text: &str) -> Result<Value, serde_json::Error> {
    serde_json::from_str(text)
        .or_else(|error| parse(text).and_then(|node| node.shape()).ok_or(error))
}

struct Reader<'a> {
    text: &'a str,
    at: usize,
}

impl<'a> Reader<'a> {
    /// The next byte that is not white space.
    fn peek(&mut self) -> Option<u8> {
        let bytes = self.text.as_bytes();
        while matches!(bytes.get(self.at), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.at += 1;
        }
        bytes.get(self.at).copied()
    }

    fn value(&mut self, depth: usize) -> Option<Node<'a>> {
        match self.peek()? {
            b'{' | b'[' if depth >= MAX_DEPTH => None,
            b'{' => {
                self.at += 1;
                let mut members = BTreeMap::new();
                while self.peek()? != b'}' {
                    let name = serde_json::from_str::<String>(self.string()?).ok()?;
                    self.peek()?;
                    self.at += 1; // the colon
                    let member = self.value(depth + 1)?;
                    // A repeated name keeps its last value, as in `serde_json`.
                    members.insert(name, member);
                    if self.peek()? == b',' {
                        self.at += 1;
                    }
                }
                self.at += 1;
                Some(Node::Object(members))
            }
            b'[' => {
                self.at += 1;
                let mut items = Vec::new();
                while self.peek()? != b']' {
                    items.push(self.value(depth + 1)?);
                    if self.peek()? == b',' {
                        self.at += 1;
                    }
                }
                self.at += 1;
                Some(Node::Array(items))
            }
            b'"' => Some(Node::Other(serde_json::from_str(self.string()?).ok()?)),
            first => {
                let start = self.at;
                let rest = &self.text.as_bytes()[start..];
                self.at += rest
                    .iter()
                    .position(|byte| b" \t\n\r,]}".contains(byte))
                    .unwrap_or(rest.len());
                let token = &self.text[start..self.at];
                if first == b'-' || first.is_ascii_digit() {
                    Some(Node::Number(token))
                } else {
                    Some(Node::Other(serde_json::from_str(token).ok()?))
                }
            }
        }
    }

    /// The string starting here, with its quotes.
    fn string(&mut self) -> Option<&'a str> {
        let start = self.at;
        let bytes = self.text.as_bytes();
        let mut at = start + 1;
        while *bytes.get(at)? != b'"' {
            at += if bytes[at] == b'\\' { 2 } else { 1 };
        }
        self.at = at + 1;
        self.text.get(start..self.at)
    }
}

/// A number in plain notation, as the dossier prints contributions: no exponent, no trailing
/// zeros, and `-0` for a negative zero. A token beyond the exact bound is printed as written.
pub(crate) fn plain_number(token: &str) -> String {
    match ExactDecimal::parse(token) {
        Ok(number) if number.is_zero() && token.starts_with('-') => "-0".to_owned(),
        Ok(number) => number.to_key_string(),
        Err(_) => token.to_owned(),
    }
}

/// A number in the notation of JSON output, as the dossier prints boundary declarations. A
/// token beyond the exact bound is printed as written.
pub(crate) fn json_number(token: &str) -> String {
    ExactDecimal::parse(token).map_or_else(|_| token.to_owned(), |number| number.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_document_serde_reads_has_the_same_shape() {
        for text in [
            " {\"a\" : [1, -2.5e3, \"x\\\"]},\", true, false, null, {}, []], \"a\\u0062\": 5 } ",
            "{\"k\":1,\"k\":2}",
            "\"\\ud83d\\ude00 plain\"",
            "[[[[0]]]]",
            "-0",
        ] {
            let expected: Value = serde_json::from_str(text).expect("valid");
            let shape = parse(text).and_then(|node| node.shape());
            assert_eq!(shape, Some(expected), "{text}");
        }
    }

    #[test]
    fn nesting_is_limited_where_serde_limits_it() {
        for depth in [126, 127, 128, 129, 200] {
            let text = format!("{}{}", "[".repeat(depth), "]".repeat(depth));
            let serde_reads = serde_json::from_str::<Value>(&text).is_ok();
            let beyond_range = format!("{}1e400{}", "[".repeat(depth), "]".repeat(depth));
            assert_eq!(
                from_str(&beyond_range).is_ok(),
                serde_reads,
                "depth {depth}"
            );
        }
    }

    #[test]
    fn numbers_keep_their_text() {
        let node = parse("{\"n\":[9007199254740992.10,1E400]}").expect("valid");
        let Some(Node::Array(items)) = node.get("n") else {
            panic!("an array");
        };
        assert!(matches!(items[0], Node::Number("9007199254740992.10")));
        assert!(matches!(items[1], Node::Number("1E400")));
    }
}
