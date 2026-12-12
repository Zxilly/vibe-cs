//! VMDL embedded text KV3: sticker anchors and ambient occlusion proxies.

use crate::Kv3Value;

pub(super) struct Layout<'a> {
    pub(super) slot: usize,
    pub(super) mesh: &'a str,
    pub(super) offset: [f32; 2],
    pub(super) scale: f32,
    pub(super) rotation: f32,
}

// VMDL stores its authoring metadata as text KV3 inside binary DATA. Read
// only the requested fields, with quoted text kept outside the delimiter counts.
pub(super) fn block(input: &str, open: char, close: char) -> Option<(&str, &str)> {
    let start = input.find(open)?;
    let mut depth = 0;
    let mut quoted = false;
    let mut escaped = false;
    for (index, char) in input.char_indices().skip_while(|(index, _)| *index < start) {
        if escaped {
            escaped = false;
        } else if char == '\\' && quoted {
            escaped = true;
        } else if char == '"' {
            quoted = !quoted;
        } else if !quoted && char == open {
            depth += 1;
        } else if !quoted && char == close {
            depth -= 1;
            if depth == 0 {
                return Some((&input[start + 1..index], &input[index + 1..]));
            }
        }
    }
    None
}

pub(super) fn value<'a>(markup: &'a str, key: &str) -> Option<&'a str> {
    markup.match_indices(key).find_map(|(index, _)| {
        if index > 0 && !markup.as_bytes()[index - 1].is_ascii_whitespace() {
            return None;
        }
        markup[index + key.len()..]
            .trim_start()
            .strip_prefix('=')
            .map(str::trim_start)
    })
}

pub(super) fn scalar<T: std::str::FromStr>(input: &str) -> Option<T> {
    input
        .split_ascii_whitespace()
        .next()?
        .trim_end_matches(',')
        .parse()
        .ok()
}

fn numbers(input: &str) -> impl Iterator<Item = f32> + '_ {
    input
        .split(|char: char| char == ',' || char.is_ascii_whitespace())
        .filter_map(|number| number.parse::<f32>().ok().filter(|value| value.is_finite()))
}

fn layout(markup: &str) -> Option<Layout<'_>> {
    let mut offset = numbers(block(value(markup, "Offset")?, '[', ']')?.0);
    let scale = scalar::<f32>(value(markup, "Scale")?)?;
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    Some(Layout {
        slot: scalar(value(markup, "Index")?)?,
        mesh: value(markup, "Mesh")?.strip_prefix('"')?.split_once('"')?.0,
        offset: [offset.next()?, offset.next()?],
        scale,
        rotation: value(markup, "Rotation")
            .and_then(scalar::<f32>)
            .filter(|value| value.is_finite())
            .unwrap_or_default(),
    })
}

pub(super) fn stickermarkup(data: &Kv3Value) -> Vec<Layout<'_>> {
    let Some((mut body, _)) = data
        .get("m_modelInfo")
        .and_then(|info| info.get("m_keyValueText"))
        .and_then(|value| value.string().ok())
        .and_then(|text| value(text, "StickerMarkup"))
        .and_then(|text| block(text, '[', ']'))
    else {
        return Vec::new();
    };
    let mut layouts = Vec::new();
    while let Some((entry, rest)) = block(body, '{', '}') {
        layouts.extend(layout(entry));
        body = rest;
    }
    layouts
}
