//! A committed view for callers exercising the read contract.
use super::*;

pub struct Snapshot {
    pub scope: Scope,
    pub rows: Vec<(Key, Entry)>,
}

impl History<Key, Entry> for Snapshot {
    fn scan(
        &self,
        scope: &Scope,
        after: Option<&Key>,
        count: usize,
    ) -> Result<Vec<(Key, Entry)>, ReadError> {
        if scope != &self.scope {
            return Err(ReadError::Unavailable);
        }
        Ok(self
            .rows
            .iter()
            .filter(|(key, _)| after.is_none_or(|a| key > a))
            .take(count)
            .cloned()
            .collect())
    }
}

#[must_use]
pub fn snapshot() -> Snapshot {
    let item = Item {
        session: "s1".into(),
        incarnation: "i1".into(),
        id: "item1".into(),
        version: 1,
    };
    let entry = Entry {
        accepted_ms: 42,
        source: None,
        message_id: Some("m1".into()),
        target: None,
        copy: None,
        item: item.clone(),
        operation: Some("op1".into()),
        producer: Producer::Person,
        wording: Wording::Original(Body {
            text: "first\nsecond ".into(),
            blocks: vec![],
            pins: vec![],
        }),
        view: View::Checking,
        reason: "Waiting for evidence".into(),
        revision: 7,
        due_ms: None,
        charged: 0,
        evidence: vec![],
        related: vec![],
        transcript: None,
    };
    Snapshot {
        scope: Scope {
            owner: "o1".into(),
            generation: 2,
            revision: 7,
            session: None,
            notices_only: false,
        },
        rows: vec![(
            Key {
                accepted_ms: 42,
                item,
            },
            entry,
        )],
    }
}
