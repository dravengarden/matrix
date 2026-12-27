//! Decode directly from the original bytes. Parsing to a JSON value first
//! would discard duplicate fields before the generated checks see them.
use actor_contract::{ActorInput, Proposal, decode};
use anyhow::Result;

pub fn input(bytes: &[u8]) -> Result<String> {
    Ok(decode::<ActorInput>(bytes)?.input_id)
}

pub fn manifest(bytes: &[u8]) -> Result<actor_contract::Manifest> {
    Ok(decode(bytes)?)
}

pub fn proposal(bytes: &[u8]) -> Result<Proposal> {
    Ok(decode(bytes)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_fields_and_unknown_shapes_fail() {
        for bad in [
            r#"{"state":"a","state":"b","log":[],"messages":[],"timers":[],"effects":[]}"#,
            r#"{"state":"a","log":[],"messages":[],"timers":[],"effects":[],"extra":true}"#,
            r#"{"state":"a","log":[],"messages":[],"timers":[],"effects":[{"effect_id":"id","kind":"x","class":"other","payload":""}]}"#,
            r#"{"state":"a","log":[],"messages":[],"timers":[],"effects":[],"log":[]}"#,
            r#"{"state":"a","log":[],"messages":[],"timers":[]}"#,
        ] {
            assert!(proposal(bad.as_bytes()).is_err(), "{bad}");
        }
    }
}
