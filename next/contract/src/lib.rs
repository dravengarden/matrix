//! Shared actor boundary. Only a committed attempt may reach a worker.
mod generated;
pub use generated::*;

/// Commit the entire turn atomically. Native attempt records alone determine
/// delivery, even when Pack state is unreadable. Compare the external generation
/// witness at startup. A mismatch makes unsettled attempts unknown and blocks
/// all dispatch until a person has reviewed it.
pub trait Ledger {
    type Error;
    fn commit(&mut self, turn: Turn) -> Result<Commit, Self::Error>;
}

/// Each committed attempt permits one operation. After an uncertain result,
/// only lookup is allowed, including when the answer to start was lost.
pub trait WorkerLink: Send + Sync {
    type Error;
    fn start(&self, attempt: &Attempt) -> impl Future<Output = Outcome> + Send;
    fn write(&self, attempt: &Attempt, content: &str) -> impl Future<Output = Outcome> + Send;
    fn stop(&self, attempt: &Attempt) -> impl Future<Output = Outcome> + Send;
    fn answer(&self, answer: &AnswerPermission) -> impl Future<Output = Outcome> + Send;
    /// Resolve the original attempt ID without issuing another start or write.
    /// Return unknown when the other side may still hold the content.
    fn lookup(&self, attempt_id: &str) -> impl Future<Output = Outcome> + Send;
    fn follow(
        &self,
        session: &str,
        cursor: &str,
    ) -> impl Future<Output = Result<Page, Self::Error>> + Send;
}

/// Preserve the original bytes at the caller on error.
pub fn decode<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> serde_json::Result<T> {
    if bytes.len() > 1_048_576 {
        return Err(serde::de::Error::custom(format!(
            "wire: expected <= 1048576 bytes, got {}",
            bytes.len()
        )));
    }
    serde_json::from_slice(bytes)
}

// Derived struct decoders also accept positional arrays. Require a map on the wire.
fn object<'de, T: serde::Deserialize<'de>, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<T, D::Error> {
    struct Object<T>(std::marker::PhantomData<T>);
    impl<'de, T: serde::Deserialize<'de>> serde::de::Visitor<'de> for Object<T> {
        type Value = T;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("an object")
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(self, map: A) -> Result<T, A::Error> {
            T::deserialize(serde::de::value::MapAccessDeserializer::new(map))
        }
    }
    d.deserialize_map(Object(std::marker::PhantomData))
}
