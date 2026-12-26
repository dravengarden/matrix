//! Decode once, before duplicate keys can collapse. Keep floating-point
//! spellings distinct so only an explicit finite answer field accepts one.
use super::Unavailable;
use serde::de::{DeserializeSeed, Error as _, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value};

pub(super) fn parse(bytes: &[u8]) -> Result<Value, Unavailable> {
    let mut decoder = serde_json::Deserializer::from_slice(bytes);
    let value = Bounded(0)
        .deserialize(&mut decoder)
        .map_err(Unavailable::caused_by)?;
    decoder.end().map_err(Unavailable::caused_by)?;
    Ok(value)
}

struct Bounded(u8);

impl<'de> DeserializeSeed<'de> for Bounded {
    type Value = Value;
    fn deserialize<D: serde::Deserializer<'de>>(self, decoder: D) -> Result<Value, D::Error> {
        if self.0 > 24 {
            return Err(D::Error::custom("nesting limit"));
        }
        decoder.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Bounded {
    type Value = Value;
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("bounded JSON with finite numbers")
    }
    fn visit_map<M: MapAccess<'de>>(self, mut access: M) -> Result<Value, M::Error> {
        let mut map = Map::new();
        while let Some(k) = access.next_key::<String>()? {
            if map.contains_key(&k) {
                return Err(M::Error::custom("duplicate field"));
            }
            map.insert(k, access.next_value_seed(Self(self.0 + 1))?);
        }
        Ok(Value::Object(map))
    }
    fn visit_seq<S: SeqAccess<'de>>(self, mut access: S) -> Result<Value, S::Error> {
        let mut items = Vec::new();
        while let Some(item) = access.next_element_seed(Self(self.0 + 1))? {
            items.push(item);
        }
        Ok(Value::Array(items))
    }
    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_str<E>(self, s: &str) -> Result<Value, E> {
        Ok(s.into())
    }
    fn visit_bool<E>(self, b: bool) -> Result<Value, E> {
        Ok(b.into())
    }
    fn visit_f64<E: serde::de::Error>(self, n: f64) -> Result<Value, E> {
        serde_json::Number::from_f64(n)
            .map(Value::Number)
            .ok_or_else(|| E::custom("non-finite"))
    }
    fn visit_i64<E>(self, n: i64) -> Result<Value, E> {
        Ok(n.into())
    }
    fn visit_u64<E>(self, n: u64) -> Result<Value, E> {
        Ok(n.into())
    }
}
