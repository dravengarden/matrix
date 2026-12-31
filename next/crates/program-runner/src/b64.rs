// Derived from the first-party Blitz supervisor; Apache-2.0 (see LICENSE-APACHE).
//! Minimal standard base64 (no dependency).

const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(T[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

pub fn decode(s: &str) -> Vec<u8> {
    let mut bits = 0u32;
    let mut n = 0;
    let mut out = Vec::new();
    for c in s.bytes().filter(|c| *c != b'=') {
        let Some(v) = T.iter().position(|t| *t == c) else {
            continue;
        };
        bits = (bits << 6) | v as u32;
        n += 6;
        if n >= 8 {
            n -= 8;
            out.push((bits >> n) as u8);
        }
    }
    out
}

/// Decode, rejecting characters outside the alphabet and bad lengths.
pub fn decode_strict(s: &str) -> Option<Vec<u8>> {
    let b = s.as_bytes();
    if !b.len().is_multiple_of(4) {
        return None;
    }
    let pad = b.iter().rev().take_while(|c| **c == b'=').count();
    if pad > 2 || b[..b.len() - pad].iter().any(|c| !T.contains(c)) {
        return None;
    }
    Some(decode(s))
}

#[cfg(test)]
mod tests {
    #[test]
    fn roundtrip() {
        for s in ["", "a", "ab", "abc", "abcd", "hello world"] {
            assert_eq!(super::decode(&super::encode(s.as_bytes())), s.as_bytes());
        }
        assert_eq!(super::encode(b"ab"), "YWI=");
        assert_eq!(super::decode_strict("YWI="), Some(b"ab".to_vec()));
        assert_eq!(super::decode_strict("YW*="), None);
        assert_eq!(super::decode_strict("YWI"), None);
    }
}
