//! Bounded recovery reads. Cursors are exclusive. Start each new sweep at zero.
use crate::{Item, Journal, decode, id};
use actor_contract::{Attempt, Effect, EffectClass, Input, Outcome};
use anyhow::{Result, ensure};
use rusqlite::params;
use std::panic::Location;

pub struct Pending {
    pub cursor: i64,
    pub actor: String,
    pub revision: u64,
    pub item: String,
    pub effect: Effect,
}

pub struct Unresolved {
    pub cursor: i64,
    pub scope: String,
    pub attempt: Attempt,
    pub outcome: Option<Outcome>,
}

pub struct Entry {
    pub cursor: i64,
    pub input_id: String,
    pub item: Item,
    pub tries: u32,
    pub blocks: bool,
    pub reason: Option<String>,
    pub raw: Option<Vec<u8>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Cause {
    NotEvaluated,
    Failed,
    AnswerRefused,
}

/// The kind of an effect whose row cannot be read.
const UNREADABLE: &str = "unreadable";

fn size(limit: u32) -> Result<u32> {
    ensure!((1..=128).contains(&limit), "invalid page size");
    Ok(limit)
}

impl Journal {
    #[track_caller]
    pub fn unclaimed(&self, after: i64, limit: u32) -> Result<Vec<Pending>> {
        // The set of these lives in the writer's connection.
        self.turn(Location::caller(), |db| {
            ensure!(!db.blocked, "review required");
            let mut stmt = db.db.prepare_cached(
                "SELECT e.cursor,l.actor,l.revision,d.input_id,e.payload,e.effect_id
            FROM unclaimed_effects u CROSS JOIN dispatchable e ON e.cursor=u.cursor
            JOIN log l USING(receipt) JOIN deliveries d ON d.id=e.item
            WHERE u.cursor>? ORDER BY u.cursor LIMIT ?",
            )?;
            let mut rows = stmt.query(params![after, size(limit)?])?;
            let mut page = Vec::new();
            while let Some(row) = rows.next()? {
                let effect_id: String = row.get(5)?;
                let actor: String = row.get(1)?;
                let item: String = row.get(3)?;
                // One that cannot be read holds its own actor and nobody else. No
                // caller knows this kind, and it differs from the stored turn.
                let effect = decode(&row.get::<_, Vec<u8>>(4)?)
                    .ok()
                    .filter(|effect: &Effect| {
                        effect.effect_id == effect_id && id(&actor).is_ok() && id(&item).is_ok()
                    })
                    .unwrap_or_else(|| Effect {
                        effect_id,
                        kind: UNREADABLE.into(),
                        class: EffectClass::NeverRepeat,
                        payload: String::new(),
                    });
                page.push(Pending {
                    cursor: row.get(0)?,
                    actor,
                    revision: row.get(2)?,
                    item,
                    effect,
                });
            }
            Ok(page)
        })
    }

    #[track_caller]
    pub fn unresolved(&self, after: i64, limit: u32) -> Result<Vec<Unresolved>> {
        self.look(Location::caller(), |db, _| {
            let mut stmt = db.prepare(
                "SELECT rowid,attempt_id FROM attempts WHERE rowid>? AND
            (outcome IS NULL OR outcome=?) ORDER BY rowid LIMIT ?",
            )?;
            let mut rows = stmt.query(params![after, crate::attempts::unknown()?, size(limit)?])?;
            let mut page = Vec::new();
            while let Some(row) = rows.next()? {
                let (scope, attempt, outcome) =
                    crate::attempts::lookup(db, &row.get::<_, String>(1)?)?
                        .ok_or_else(|| anyhow::anyhow!("missing attempt"))?;
                page.push(Unresolved {
                    cursor: row.get(0)?,
                    scope,
                    attempt,
                    outcome,
                });
            }
            Ok(page)
        })
    }

    #[track_caller]
    pub fn due(&self, now_ms: u64, after_actor: &str, limit: u32) -> Result<Vec<String>> {
        self.look(Location::caller(), |db, _| {
        ensure!(!self.needs_review(), "review required");
        let mut stmt=db.prepare("SELECT DISTINCT recipient FROM deliveries d WHERE
            recipient>? AND consumed IS NULL AND parked=0 AND due_at_ms<=?
            AND NOT EXISTS(SELECT 1 FROM deliveries WHERE recipient=d.recipient AND parked=1 AND critical=1)
            ORDER BY recipient LIMIT ?")?;
        let mut rows = stmt.query(params![after_actor, now_ms, size(limit)?])?;
        let mut page = Vec::new();
        while let Some(row) = rows.next()? {
            let actor: String = row.get(0)?;
            page.push(actor);
        }
        Ok(page)
})
    }

    /// Whether a critical input holds this actor.
    #[track_caller]
    pub fn holds(&self, actor: &str) -> Result<bool> {
        self.look(Location::caller(), |db, _| {
            Ok(db.query_row(
            "SELECT EXISTS(SELECT 1 FROM deliveries WHERE recipient=? AND parked=1 AND critical=1)",
            [actor],
            |r| r.get(0),
        )?)
        })
    }

    /// The inputs that hold their actor or carry the reason of a failure, in
    /// one pass over its inputs. Paging through `items` sorts them for each page.
    #[track_caller]
    pub fn troubled(&self, actor: &str) -> Result<Vec<Entry>> {
        self.entries(
            "SELECT id,input_id,tries,critical AND parked,reason,raw FROM deliveries
            WHERE recipient=? AND (reason IS NOT NULL OR (parked=1 AND critical=1)) ORDER BY id",
            actor,
            params![actor],
        )
    }

    #[track_caller]
    pub fn items(&self, actor: &str, after: i64, limit: u32) -> Result<Vec<Entry>> {
        self.entries(
            "SELECT id,input_id,tries,critical AND parked,reason,raw FROM deliveries
            WHERE recipient=? AND id>? ORDER BY id LIMIT ?",
            actor,
            params![actor, after, size(limit)?],
        )
    }

    #[track_caller]
    fn entries(
        &self,
        sql: &str,
        actor: &str,
        values: &[&dyn rusqlite::ToSql],
    ) -> Result<Vec<Entry>> {
        self.look(Location::caller(), |db, _| {
            let mut stmt = db.prepare_cached(sql)?;
            let mut rows = stmt.query(values)?;
            let mut page = Vec::new();
            while let Some(row) = rows.next()? {
                let input_id: String = row.get(1)?;
                id(&input_id)?;
                let item = crate::attempts::item(db, self.needs_review(), actor, &input_id)?
                    .ok_or_else(|| anyhow::anyhow!("missing input"))?;
                page.push(Entry {
                    cursor: row.get(0)?,
                    input_id,
                    item,
                    tries: row.get(2)?,
                    blocks: row.get(3)?,
                    reason: row.get(4)?,
                    raw: row.get(5)?,
                });
            }
            Ok(page)
        })
    }

    /// Keep private diagnostics with the exact input. Only a failure before
    /// evaluation may be retried automatically, at most twice.
    #[track_caller]
    pub fn set_aside(
        &self,
        actor: &str,
        input_id: &str,
        expected_rev: u64,
        cause: Cause,
        reason: &str,
        answer: Option<&[u8]>,
    ) -> Result<()> {
        ensure!(
            answer.is_none_or(|s| s.len() <= 1_048_576),
            "answer too large"
        );
        let mut end = reason.len().min(1024);
        while !reason.is_char_boundary(end) {
            end -= 1;
        }
        let reason = reason[..end].trim();
        let reason = if reason.is_empty() {
            "evaluation unavailable"
        } else {
            reason
        };
        self.turn(Location::caller(), |db| db.write(|tx|{
            let (payload,tries):(Vec<u8>,u32)=tx.query_row(
                "SELECT payload,tries FROM deliveries WHERE recipient=?1 AND input_id=?2 AND consumed IS NULL AND parked=0
                 AND ?3=(SELECT coalesce(max(revision),0) FROM log WHERE actor=?1)",
                params![actor,input_id,expected_rev],|r|Ok((r.get(0)?,r.get(1)?)))?;
            let critical=!matches!(decode::<Input>(&payload)?,Input::Message(_)|Input::Timer(_));
            let park = cause != Cause::NotEvaluated || tries >= 2;
            tx.execute("UPDATE deliveries SET tries=tries+1,parked=?,critical=?,reason=?,raw=? WHERE recipient=? AND input_id=?",
                params![park,critical,reason,answer,actor,input_id])?;
            if park && critical {
                crate::hold::carry(tx, actor, input_id)?;
            }
            Ok(())
        }))
    }

    /// Only on explicit review. No outgoing attempt is changed.
    #[track_caller]
    pub fn resume(&self, actor: &str, input_id: &str) -> Result<()> {
        self.turn(Location::caller(), |db| db.write(|tx|{
            let changed=tx.execute("UPDATE deliveries SET parked=0,tries=0 WHERE recipient=? AND input_id=? AND parked=1 AND consumed IS NULL",
                [actor,input_id])?;
            ensure!(changed==1,"no held input");
            Ok(())
        }))
    }
}
