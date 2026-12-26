//! Keep duplicate members visible until checked. Deserializing directly into
//! Value would silently select the last one. The descriptor checks the shape.
use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value};
use std::fmt;

pub(super) struct Reply(pub Value);

impl<'de> Deserialize<'de> for Reply {
    fn deserialize<D: Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {
        decoder.deserialize_any(Read)
    }
}

struct Read;

impl<'de> Visitor<'de> for Read {
    type Value = Reply;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a closed operation reply")
    }

    fn visit_unit<E>(self) -> Result<Reply, E> {
        Ok(Reply(Value::Null))
    }

    fn visit_bool<E>(self, v: bool) -> Result<Reply, E> {
        Ok(Reply(v.into()))
    }

    fn visit_i64<E>(self, v: i64) -> Result<Reply, E> {
        Ok(Reply(v.into()))
    }

    fn visit_u64<E>(self, v: u64) -> Result<Reply, E> {
        Ok(Reply(v.into()))
    }

    fn visit_str<E>(self, v: &str) -> Result<Reply, E> {
        Ok(Reply(v.into()))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Reply, A::Error> {
        let mut items = Vec::new();
        while let Some(Reply(value)) = seq.next_element()? {
            if items.len() == 8192 {
                return Err(de::Error::custom("oversized list"));
            }
            items.push(value);
        }
        Ok(Reply(Value::Array(items)))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Reply, A::Error> {
        let mut fields = Map::new();
        while let Some((key, Reply(value))) = map.next_entry::<String, Reply>()? {
            if fields.len() == 256 || fields.insert(key, value).is_some() {
                return Err(de::Error::custom("oversized or ambiguous object"));
            }
        }
        Ok(Reply(Value::Object(fields)))
    }
}
