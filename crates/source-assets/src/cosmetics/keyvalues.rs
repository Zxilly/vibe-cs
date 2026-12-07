use std::collections::BTreeMap;

use crate::Result;

use super::{MAXIMUM_CATALOG_DEPTH, MAXIMUM_CATALOG_TOKENS, catalog_error};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum KvValue {
    Text(String),
    Object(BTreeMap<String, KvValue>),
}

impl KvValue {
    pub(crate) fn object(&self) -> Option<&BTreeMap<String, Self>> {
        match self {
            Self::Object(value) => Some(value),
            Self::Text(_) => None,
        }
    }

    pub(crate) fn text(&self) -> Option<&str> {
        match self {
            Self::Text(value) => Some(value),
            Self::Object(_) => None,
        }
    }

    pub(crate) fn child(&self, key: &str) -> Option<&Self> {
        self.object()?.get(key)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Text(String),
    Open,
    Close,
}

pub(crate) fn decode_catalog_text(bytes: &[u8]) -> Result<String> {
    if bytes.starts_with(&[0xff, 0xfe]) {
        let content = &bytes[2..];
        if !content.len().is_multiple_of(2) {
            return Err(catalog_error(0, "UTF-16LE input has an odd byte count"));
        }
        let words = content
            .as_chunks::<2>()
            .0
            .iter()
            .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
            .collect::<Vec<_>>();
        return String::from_utf16(&words)
            .map_err(|_| catalog_error(0, "UTF-16LE input contains invalid surrogate pairs"));
    }
    let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes);
    String::from_utf8(bytes.to_vec())
        .map_err(|_| catalog_error(0, "catalog input is not valid UTF-8 or UTF-16LE"))
}

pub(crate) fn parse_key_values(input: &str) -> Result<KvValue> {
    let tokens = tokenize(input)?;
    let mut cursor = 0;
    let object = parse_object(&tokens, &mut cursor, false, 0)?;
    if cursor != tokens.len() {
        return Err(catalog_error(cursor, "unexpected trailing token"));
    }
    Ok(KvValue::Object(object))
}

fn tokenize(input: &str) -> Result<Vec<Token>> {
    let bytes = input.as_bytes();
    let mut tokens = Vec::new();
    let mut cursor = 0;
    while cursor < bytes.len() {
        if bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
            continue;
        }
        if bytes[cursor] == b'/' && bytes.get(cursor + 1) == Some(&b'/') {
            cursor += 2;
            while cursor < bytes.len() && bytes[cursor] != b'\n' {
                cursor += 1;
            }
            continue;
        }
        match bytes[cursor] {
            b'{' => {
                tokens.push(Token::Open);
                cursor += 1;
            }
            b'}' => {
                tokens.push(Token::Close);
                cursor += 1;
            }
            b'"' => {
                let start = cursor;
                cursor += 1;
                let mut value = String::new();
                while cursor < bytes.len() {
                    match bytes[cursor] {
                        b'"' => {
                            cursor += 1;
                            break;
                        }
                        b'\\' => {
                            cursor += 1;
                            let escaped = *bytes
                                .get(cursor)
                                .ok_or_else(|| catalog_error(start, "unterminated escape"))?;
                            value.push(match escaped {
                                b'n' => '\n',
                                b't' => '\t',
                                b'r' => '\r',
                                b'"' => '"',
                                b'\\' => '\\',
                                other => char::from(other),
                            });
                            cursor += 1;
                        }
                        byte if byte.is_ascii() => {
                            value.push(char::from(byte));
                            cursor += 1;
                        }
                        _ => {
                            let remaining = &input[cursor..];
                            let character = remaining
                                .chars()
                                .next()
                                .ok_or_else(|| catalog_error(cursor, "invalid UTF-8 boundary"))?;
                            value.push(character);
                            cursor += character.len_utf8();
                        }
                    }
                }
                if cursor > bytes.len() || bytes.get(cursor.saturating_sub(1)) != Some(&b'"') {
                    return Err(catalog_error(start, "unterminated quoted string"));
                }
                tokens.push(Token::Text(value));
            }
            _ => {
                let start = cursor;
                while cursor < bytes.len()
                    && !bytes[cursor].is_ascii_whitespace()
                    && !matches!(bytes[cursor], b'{' | b'}')
                {
                    cursor += 1;
                }
                let value = input
                    .get(start..cursor)
                    .ok_or_else(|| catalog_error(start, "invalid token boundary"))?;
                tokens.push(Token::Text(value.to_owned()));
            }
        }
        if tokens.len() > MAXIMUM_CATALOG_TOKENS {
            return Err(catalog_error(cursor, "catalog token limit exceeded"));
        }
    }
    Ok(tokens)
}

fn parse_object(
    tokens: &[Token],
    cursor: &mut usize,
    expect_close: bool,
    depth: usize,
) -> Result<BTreeMap<String, KvValue>> {
    let mut values = BTreeMap::new();
    loop {
        match tokens.get(*cursor) {
            Some(Token::Close) if expect_close => {
                *cursor += 1;
                return Ok(values);
            }
            None if !expect_close => return Ok(values),
            None => return Err(catalog_error(*cursor, "missing closing brace")),
            Some(Token::Text(_)) => {}
            Some(_) => return Err(catalog_error(*cursor, "expected a key")),
        }
        let Token::Text(key) = &tokens[*cursor] else {
            unreachable!();
        };
        *cursor += 1;
        let value = match tokens.get(*cursor) {
            Some(Token::Text(value)) => {
                *cursor += 1;
                KvValue::Text(value.clone())
            }
            Some(Token::Open) => {
                *cursor += 1;
                if depth >= MAXIMUM_CATALOG_DEPTH {
                    return Err(catalog_error(
                        *cursor,
                        "catalog object nesting limit exceeded",
                    ));
                }
                KvValue::Object(parse_object(tokens, cursor, true, depth + 1)?)
            }
            _ => return Err(catalog_error(*cursor, "expected a value or object")),
        };
        match (values.get_mut(key), value) {
            (Some(KvValue::Object(existing)), KvValue::Object(additional)) => {
                merge_objects(existing, additional);
            }
            (_, value) => {
                values.insert(key.clone(), value);
            }
        }
    }
}

fn merge_objects(target: &mut BTreeMap<String, KvValue>, source: BTreeMap<String, KvValue>) {
    for (key, value) in source {
        match (target.get_mut(&key), value) {
            (Some(KvValue::Object(existing)), KvValue::Object(additional)) => {
                merge_objects(existing, additional);
            }
            (_, value) => {
                target.insert(key, value);
            }
        }
    }
}
