//! Deterministic post-translation verifier guarding RFC 2119 normative
//! keywords, spec/change IDs, `Verified-by:` anchors, URLs, and inline code
//! spans. Blocks failing verification are marked `unverified` and never written
//! to `doc_translation_cache`.

use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ValidationOutcome {
    Verified,
    Unverified(String),
}

const RFC_2119_PHRASES: &[&str] = &[
    "MUST NOT",
    "SHALL NOT",
    "SHOULD NOT",
    "MUST",
    "REQUIRED",
    "SHALL",
    "SHOULD",
    "MAY",
];

pub fn verify_translation(en_markdown: &str, translated_md: &str) -> ValidationOutcome {
    if translated_md.trim().is_empty() {
        return ValidationOutcome::Unverified("empty translation output".to_owned());
    }
    let en_code = extract_inline_code_spans(en_markdown);
    let zh_code = extract_inline_code_spans(translated_md);
    if en_code != zh_code {
        return ValidationOutcome::Unverified(format!(
            "inline code span mismatch (expected {}, got {})",
            format_multiset(&en_code),
            format_multiset(&zh_code)
        ));
    }

    let en_no_code = strip_inline_code_spans(en_markdown);
    let zh_no_code = strip_inline_code_spans(translated_md);

    let en_rfc = extract_rfc2119_keywords(&join_soft_breaks(&en_no_code));
    let zh_rfc = extract_rfc2119_keywords(&join_soft_breaks(&zh_no_code));
    if en_rfc != zh_rfc {
        return ValidationOutcome::Unverified(format!(
            "RFC 2119 keyword mismatch (expected {}, got {})",
            format_multiset(&en_rfc),
            format_multiset(&zh_rfc)
        ));
    }

    let en_ids = extract_spec_ids(en_markdown);
    let zh_ids = extract_spec_ids(translated_md);
    if en_ids != zh_ids {
        return ValidationOutcome::Unverified(format!(
            "spec identifier mismatch (expected {}, got {})",
            format_multiset(&en_ids),
            format_multiset(&zh_ids)
        ));
    }

    let en_anchors = extract_verified_by_anchors(en_markdown);
    let zh_anchors = extract_verified_by_anchors(translated_md);
    if en_anchors != zh_anchors {
        return ValidationOutcome::Unverified(format!(
            "Verified-by anchor mismatch (expected {}, got {})",
            format_multiset(&en_anchors),
            format_multiset(&zh_anchors)
        ));
    }

    let en_urls = extract_urls(en_markdown);
    let zh_urls = extract_urls(translated_md);
    if en_urls != zh_urls {
        return ValidationOutcome::Unverified(format!(
            "URL mismatch (expected {}, got {})",
            format_multiset(&en_urls),
            format_multiset(&zh_urls)
        ));
    }

    ValidationOutcome::Verified
}

fn format_multiset(map: &BTreeMap<String, usize>) -> String {
    if map.is_empty() {
        return "none".to_owned();
    }
    map.iter()
        .take(6)
        .map(|(k, v)| {
            if *v == 1 {
                k.clone()
            } else {
                format!("{k}×{v}")
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Markdown renders a line break inside a paragraph as a space, also within a
/// code span, and drops the indentation around it. Source text is hard-wrapped
/// and a translation usually is not, so a wrap is not a difference.
fn join_soft_breaks(text: &str) -> String {
    if !text.contains('\n') {
        return text.to_owned();
    }
    let mut joined = String::with_capacity(text.len());
    for (index, line) in text.split('\n').enumerate() {
        if index == 0 {
            joined.push_str(line.trim_end());
        } else {
            joined.push(' ');
            joined.push_str(line.trim());
        }
    }
    joined
}

fn extract_inline_code_spans(text: &str) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'`' {
            i += 1;
            continue;
        }
        let start_ticks = i;
        while i < bytes.len() && bytes[i] == b'`' {
            i += 1;
        }
        let tick_len = i - start_ticks;
        let content_start = i;
        let mut found = None;
        while i < bytes.len() {
            if bytes[i] == b'`' {
                let close_start = i;
                while i < bytes.len() && bytes[i] == b'`' {
                    i += 1;
                }
                if i - close_start == tick_len {
                    found = Some(&text[content_start..close_start]);
                    break;
                }
            } else {
                i += 1;
            }
        }
        if let Some(span) = found {
            *counts.entry(join_soft_breaks(span)).or_insert(0) += 1;
        } else {
            break;
        }
    }
    counts
}

fn strip_inline_code_spans(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'`' {
            let ch = text[i..].chars().next().unwrap_or(' ');
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        let start_ticks = i;
        while i < bytes.len() && bytes[i] == b'`' {
            i += 1;
        }
        let tick_len = i - start_ticks;
        let mut closed = false;
        let mut j = i;
        while j < bytes.len() {
            if bytes[j] == b'`' {
                let close_start = j;
                while j < bytes.len() && bytes[j] == b'`' {
                    j += 1;
                }
                if j - close_start == tick_len {
                    out.push(' ');
                    i = j;
                    closed = true;
                    break;
                }
            } else {
                j += 1;
            }
        }
        if !closed {
            out.push_str(&text[start_ticks..i]);
        }
    }
    out
}

fn is_ascii_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'
}

fn extract_rfc2119_keywords(text: &str) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let prev_ok = i == 0 || !is_ascii_word(bytes[i - 1]);
        let mut matched = None;
        if prev_ok {
            for &phrase in RFC_2119_PHRASES {
                let len = phrase.len();
                if i + len <= bytes.len()
                    && &bytes[i..i + len] == phrase.as_bytes()
                    && (i + len == bytes.len() || !is_ascii_word(bytes[i + len]))
                {
                    matched = Some(phrase);
                    break;
                }
            }
        }
        if let Some(phrase) = matched {
            *counts.entry(phrase.to_owned()).or_insert(0) += 1;
            i += phrase.len();
        } else {
            i += 1;
        }
    }
    counts
}

fn is_crockford_lower(byte: u8) -> bool {
    matches!(
        byte,
        b'0'..=b'9' | b'a'..=b'h' | b'j'..=b'k' | b'm'..=b'n' | b'p'..=b't' | b'v'..=b'z'
    )
}

fn extract_spec_ids(text: &str) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let prev_ok = i == 0 || !is_ascii_word(bytes[i - 1]);
        if prev_ok {
            let prefix_hit = (i + 10 <= bytes.len()
                && (bytes[i..].starts_with(b"req-")
                    || bytes[i..].starts_with(b"chg-")
                    || bytes[i..].starts_with(b"adr-"))
                && bytes[i + 4..i + 10].iter().all(|b| is_crockford_lower(*b))
                && (i + 10 == bytes.len() || !is_ascii_word(bytes[i + 10])))
            .then_some(10);
            if let Some(len) = prefix_hit {
                *counts.entry(text[i..i + len].to_owned()).or_insert(0) += 1;
                i += len;
                continue;
            }
            if i + 4 <= bytes.len()
                && bytes[i..].starts_with(b"CR-")
                && bytes[i + 3].is_ascii_digit()
            {
                let mut end = i + 3;
                while end < bytes.len() && bytes[end].is_ascii_digit() {
                    end += 1;
                }
                if end == bytes.len() || !is_ascii_word(bytes[end]) {
                    *counts.entry(text[i..end].to_owned()).or_insert(0) += 1;
                    i = end;
                    continue;
                }
            }
        }
        i += 1;
    }
    counts
}

fn extract_verified_by_anchors(text: &str) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    for line in text.lines() {
        let Some(pos) = line.find("Verified-by:") else {
            continue;
        };
        let rest = &line[pos + "Verified-by:".len()..];
        for span in extract_inline_code_spans(rest).into_keys() {
            if span.starts_with("test:")
                || span.starts_with("story:")
                || span.starts_with("check:")
                || span.starts_with("manual:")
            {
                *counts.entry(span).or_insert(0) += 1;
            }
        }
    }
    counts
}

fn extract_urls(text: &str) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let scheme_len = if bytes[i..].starts_with(b"https://") {
            Some(8)
        } else if bytes[i..].starts_with(b"http://") {
            Some(7)
        } else {
            None
        };
        let Some(len) = scheme_len else {
            i += 1;
            continue;
        };
        let mut end = i + len;
        while end < bytes.len() {
            let b = bytes[end];
            if !b.is_ascii()
                || b.is_ascii_whitespace()
                || matches!(b, b')' | b']' | b'>' | b'"' | b'\'' | b'`')
            {
                break;
            }
            end += 1;
        }
        let url = text[i..end].trim_end_matches(['.', ',', ';']);
        if url.len() > len {
            *counts.entry(url.to_owned()).or_insert(0) += 1;
        }
        i = end;
    }
    counts
}
