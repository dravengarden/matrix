//! Agent-facing entity identifiers (CR-13). These are opaque, non-secret
//! identifiers; neither their value nor their length grants authority.
use rand::RngCore as _;

pub const ALPHABET: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";
pub const TIER_S: usize = 6;
pub const TIER_M: usize = 8;
pub const TIER_L: usize = 10;

#[cfg(any(test, feature = "test-support"))]
tokio::task_local! {
    static SEEDED: std::cell::RefCell<rand::rngs::StdRng>;
}

/// Work whose new IDs come from `seed`, so that a test can write them down.
#[cfg(any(test, feature = "test-support"))]
pub async fn seeded<T>(seed: u64, work: impl Future<Output = T>) -> T {
    let random = rand::SeedableRng::seed_from_u64(seed);
    SEEDED.scope(std::cell::RefCell::new(random), work).await
}

/// Where the seeded IDs are now, to take the same ones again.
#[cfg(any(test, feature = "test-support"))]
pub(crate) fn position() -> Option<rand::rngs::StdRng> {
    SEEDED.try_with(|random| random.borrow().clone()).ok()
}

/// Work that takes the IDs from `position` on.
#[cfg(any(test, feature = "test-support"))]
pub(crate) fn again<T>(position: rand::rngs::StdRng, work: impl FnOnce() -> T) -> T {
    SEEDED.sync_scope(std::cell::RefCell::new(position), work)
}

#[must_use]
pub fn mint(prefix: &str, len: usize) -> String {
    let mut bytes = vec![0; len.checked_mul(5).expect("short ID length").div_ceil(8)];
    #[cfg(any(test, feature = "test-support"))]
    if SEEDED
        .try_with(|random| random.borrow_mut().fill_bytes(&mut bytes))
        .is_ok()
    {
        return mint_deterministic(prefix, &bytes, len);
    }
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    mint_deterministic(prefix, &bytes, len)
}

/// Encode the first `len * 5` bits (most significant bit first) of a digest.
/// There is no padding or reduction modulo an uneven alphabet size.
///
/// # Panics
/// If `bytes` does not contain enough bits for the requested length.
#[must_use]
pub fn mint_deterministic(prefix: &str, bytes: &[u8], len: usize) -> String {
    let mut result = format!("{prefix}-");
    let mut buffer = 0_u16;
    let mut bits = 0;
    let mut bytes = bytes.iter();
    for _ in 0..len {
        if bits < 5 {
            buffer = (buffer << 8) | u16::from(*bytes.next().expect("short ID digest too short"));
            bits += 8;
        }
        bits -= 5;
        let index = usize::from((buffer >> bits) & 31);
        result.push(char::from(ALPHABET[index]));
    }
    result
}

#[must_use]
pub fn mint_s(prefix: &str) -> String {
    mint(prefix, TIER_S)
}

#[must_use]
pub fn mint_m(prefix: &str) -> String {
    mint(prefix, TIER_M)
}

#[must_use]
pub fn mint_l(prefix: &str) -> String {
    mint(prefix, TIER_L)
}

/// Validate the newly minted shape, not the set of IDs existing in storage.
/// Legacy IDs must continue to be accepted by lookup/route validators.
#[must_use]
pub fn is_crockford_body(body: &str, len: usize) -> bool {
    body.len() == len && body.bytes().all(|byte| ALPHABET.contains(&byte))
}

#[must_use]
pub fn is_prefixed_crockford(value: &str, prefix: &str, len: usize) -> bool {
    value
        .strip_prefix(prefix)
        .and_then(|suffix| suffix.strip_prefix('-'))
        .is_some_and(|body| is_crockford_body(body, len))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alphabet_is_exact_and_excludes_ambiguous_letters() {
        assert!(is_crockford_body("0123456789abcdefghjkmnpqrstvwxyz", 32));
        for body in [
            "iiiiii", "llllll", "oooooo", "uuuuuu", "ABCDEF", "abcde-", "é2345",
        ] {
            assert!(!is_crockford_body(body, TIER_S), "{body}");
        }
        assert!(!is_crockford_body("12345", TIER_S));
        assert!(!is_prefixed_crockford("f-1234567", "f", TIER_S));
        assert!(!is_prefixed_crockford("f-123456", "fo", TIER_S));
        assert!(!is_prefixed_crockford("f_123456", "f", TIER_S));
        assert!(is_prefixed_crockford("f-123xyz", "f", TIER_S));
    }

    #[test]
    fn deterministic_ids_use_contiguous_leading_bits() {
        let bytes = [0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef];
        assert_eq!(mint_deterministic("sd", &bytes, TIER_M), "sd-04hmasw9");
        assert_eq!(mint_deterministic("sd", &bytes[..5], TIER_M), "sd-04hmasw9");
        assert_eq!(mint_deterministic("f", &[0; 4], TIER_S), "f-000000");
        assert_eq!(mint_deterministic("op", &[255; 7], TIER_L), "op-zzzzzzzzzz");
        // The final partial byte only contributes its high bits.
        assert_eq!(mint_deterministic("f", &[0, 0, 0, 3], TIER_S), "f-000000");
        assert_eq!(mint_deterministic("f", &[0, 0, 0, 4], TIER_S), "f-000001");
    }

    #[test]
    fn every_five_bit_value_is_representable_at_every_position() {
        for len in [TIER_S, TIER_M, TIER_L] {
            for pos in 0..len {
                for (index, &expected) in ALPHABET.iter().enumerate() {
                    let mut bytes = [0_u8; 7];
                    for bit in 0..5 {
                        let offset = pos * 5 + bit;
                        let value = (index >> (4 - bit)) & 1;
                        bytes[offset / 8] |= u8::try_from(value).unwrap() << (7 - offset % 8);
                    }
                    let id = mint_deterministic("x", &bytes, len);
                    assert_eq!(id.as_bytes()[2 + pos], expected);
                    assert_eq!(
                        id[2..].bytes().filter(|&byte| byte != b'0').count(),
                        usize::from(index != 0)
                    );
                }
            }
        }
    }

    #[test]
    fn random_mints_have_exact_shape_and_cover_all_bits() {
        for len in [TIER_S, TIER_M, TIER_L] {
            let mut counts = vec![[0; 32]; len];
            for _ in 0..2048 {
                let id = mint("test", len);
                assert!(is_prefixed_crockford(&id, "test", len));
                for (pos, byte) in id[5..].bytes().enumerate() {
                    counts[pos][ALPHABET.iter().position(|&b| b == byte).unwrap()] += 1;
                }
            }
            // Expected 64 occurrences per character per position. Wide
            // bounds catch lost or biased bits without a fragile RNG test.
            assert!(counts.iter().flatten().all(|&n| (16..=128).contains(&n)));
        }
    }

    #[test]
    #[should_panic(expected = "short ID digest too short")]
    fn deterministic_short_input_is_rejected() {
        let _ = mint_deterministic("sd", &[0], TIER_M);
    }
}
