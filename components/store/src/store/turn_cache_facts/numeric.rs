use super::super::MAX_SAFE_TOKENS;

/// Base for splitting non-negative `i64` token counters into two SQL `SUM`
/// limbs (`2^30 = 1_073_741_824`) so neither SQLite's 64-bit signed `SUM` nor
/// PostgreSQL's `BIGINT` cast can overflow even across millions of max-sized
/// (`2^53 - 1`) turns.
const TOKEN_LIMB_BASE: u128 = 1_073_741_824;

pub(super) fn combine_limbs(hi: i64, lo: i64) -> u128 {
    let hi_u = u128::try_from(hi).unwrap_or(0);
    let lo_u = u128::try_from(lo).unwrap_or(0);
    hi_u.saturating_mul(TOKEN_LIMB_BASE).saturating_add(lo_u)
}

pub(super) fn clamp_safe_json_tokens(value: u128, saturated: &mut bool) -> u64 {
    if value > u128::from(MAX_SAFE_TOKENS) {
        *saturated = true;
        MAX_SAFE_TOKENS
    } else {
        u64::try_from(value).unwrap_or(MAX_SAFE_TOKENS)
    }
}

#[allow(clippy::cast_precision_loss)]
pub(super) fn ratio(numerator: u64, denominator: u64) -> Option<f64> {
    (denominator > 0).then_some(numerator as f64 / denominator as f64)
}

pub(super) fn to_u64(value: i64) -> u64 {
    u64::try_from(value).unwrap_or(0)
}
