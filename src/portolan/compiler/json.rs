use super::{Error, Result, nfc};
use serde::{
    Deserialize, Deserializer,
    de::{self, MapAccess, SeqAccess, Visitor},
};
use serde_json::Value;
use std::fmt;
struct Strict(Value);
struct Parse;
impl<'de> Deserialize<'de> for Strict {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        d.deserialize_any(Parse).map(Strict)
    }
}
impl<'de> Visitor<'de> for Parse {
    type Value = Value;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("closed JSON")
    }
    fn visit_map<M: MapAccess<'de>>(self, mut m: M) -> std::result::Result<Value, M::Error> {
        let mut obj = serde_json::Map::new();
        while let Some(k) = m.next_key::<String>()? {
            if !nfc::valid(&k) || obj.contains_key(&k) {
                return Err(de::Error::custom("invalid name"));
            }
            obj.insert(k, m.next_value::<Strict>()?.0);
        }
        Ok(Value::Object(obj))
    }
    fn visit_seq<S: SeqAccess<'de>>(self, mut s: S) -> std::result::Result<Value, S::Error> {
        let mut out = Vec::new();
        while let Some(v) = s.next_element::<Strict>()? {
            out.push(v.0)
        }
        Ok(Value::Array(out))
    }
    fn visit_bool<E>(self, b: bool) -> std::result::Result<Value, E> {
        Ok(b.into())
    }
    fn visit_str<E: de::Error>(self, s: &str) -> std::result::Result<Value, E> {
        if !nfc::valid(s) {
            return Err(E::custom("invalid text"));
        }
        Ok(s.into())
    }
    fn visit_unit<E>(self) -> std::result::Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_i64<E: de::Error>(self, i: i64) -> std::result::Result<Value, E> {
        if i.unsigned_abs() > 9_007_199_254_740_991 {
            return Err(E::custom("unsafe integer"));
        }
        Ok(i.into())
    }
    fn visit_u64<E: de::Error>(self, i: u64) -> std::result::Result<Value, E> {
        self.visit_i64(i.try_into().map_err(E::custom)?)
    }
}
pub fn parse(bytes: &[u8]) -> Result<Value> {
    serde_json::from_slice::<Strict>(bytes)
        .map(|s| s.0)
        .map_err(Error(4).redacted())
}
/// The version-one schemas use the safe integer subset of I-JSON.
pub fn canonical(v: &Value) -> String {
    match v {
        Value::Array(a) => format!(
            "[{}]",
            a.iter().map(canonical).collect::<Vec<_>>().join(",")
        ),
        Value::Object(m) => {
            let mut keys = m.keys().collect::<Vec<_>>();
            keys.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
            format!(
                "{{{}}}",
                keys.into_iter()
                    .map(|k| format!("{}:{}", serde_json::to_string(k).unwrap(), canonical(&m[k])))
                    .collect::<Vec<_>>()
                    .join(",")
            )
        }
        _ => v.to_string(),
    }
}
