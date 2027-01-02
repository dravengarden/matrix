//! The names that a session of the owner gave to accounts. They stand before
//! those of the deployed configuration. A name is a label beside the ID.
//!
//! They are one of the lists that `service_orders` keeps: the revision first,
//! then a row of an account and its name, divided by a tab.
use crate::join::Joined;
use anyhow::{Context as _, Result, ensure};
use rusqlite::{OptionalExtension, Transaction};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const LIST: &str = "account_names";

#[derive(Default)]
pub struct Names {
    pub revision: u64,
    names: BTreeMap<String, String>,
}

impl Names {
    /// The names of now.
    pub fn now(root: &Joined) -> Result<Self> {
        root.journal().read_with(Self::read)
    }

    pub fn read(tx: &Transaction<'_>) -> Result<Self> {
        let kept: Option<String> = tx
            .query_row(
                "SELECT keys FROM service_orders WHERE name=?",
                [LIST],
                |r| r.get(0),
            )
            .optional()?;
        let Some(kept) = kept else {
            return Ok(Self::default());
        };
        let rows: Vec<String> = serde_json::from_str(&kept)?;
        let (revision, rows) = rows.split_first().context("empty names")?;
        Ok(Self {
            revision: revision.parse()?,
            names: rows
                .iter()
                .filter_map(|row| row.split_once('\t'))
                .map(|(id, name)| (id.into(), name.into()))
                .collect(),
        })
    }

    pub(super) fn get(&self, account: &str) -> Option<&str> {
        self.names.get(account).map(String::as_str)
    }

    /// Over the names that the configuration gave.
    pub(super) fn over(self, list: &mut Value) {
        for (account, name) in self.names {
            list["display_names"]["accounts"][account] = json!(name);
        }
    }

    fn store(&self, tx: &Transaction<'_>) -> Result<()> {
        let names = self.names.iter().map(|(id, name)| format!("{id}\t{name}"));
        let rows: Vec<_> = std::iter::once(self.revision.to_string())
            .chain(names)
            .collect();
        tx.execute(
            "INSERT OR REPLACE INTO service_orders VALUES(?,?)",
            (LIST, serde_json::to_string(&rows)?),
        )?;
        Ok(())
    }
}

/// A rename by a session: its receipt and the name are one write.
pub struct Rename<'a> {
    pub caller: &'a str,
    pub operation: &'a str,
    pub digest: &'a str,
    pub expected: u64,
    /// The account that the caller named, and the one that carries the name.
    pub account: (&'a str, &'a str),
    pub label: &'a str,
}

/// The code of a refusal is that of the old Matrix.
pub type Answer = std::result::Result<Value, &'static str>;

impl Rename<'_> {
    /// Every open page reads its lists again afterwards.
    pub fn run(&self, root: &Joined, now: u64) -> Result<Answer> {
        ensure!(!root.journal().needs_review(), "unavailable");
        let done = root.journal().write_with(|tx| self.store(tx, now))?;
        root.changed("");
        Ok(done)
    }

    fn store(&self, tx: &Transaction<'_>, now: u64) -> Result<Answer> {
        if let Some((digest, receipt)) = receipt(tx, self.caller, self.operation)? {
            return Ok(if digest == self.digest {
                Ok(receipt)
            } else {
                Err("operation_conflict")
            });
        }
        let label = self.label.trim();
        if label.is_empty() || label.len() > 128 || label.chars().any(char::is_control) {
            return Ok(Err("invalid_account"));
        }
        let mut names = Names::read(tx)?;
        if names.revision != self.expected {
            return Ok(Err("revision_conflict"));
        }
        names.revision += 1;
        names.names.insert(self.account.1.into(), label.into());
        names.store(tx)?;
        let done =
            json!({"status":"committed","revision":names.revision,"account_id":self.account.0});
        let n = tx.execute(
            "INSERT INTO agent_operations(caller,operation,digest,created_ms,receipt) VALUES(?,?,?,?,?)",
            (self.caller, key(self.operation), self.digest, now, done.to_string()),
        )?;
        ensure!(n == 1, "no receipt");
        Ok(Ok(done))
    }
}

fn key(operation: &str) -> String {
    format!("accounts/{operation}")
}

/// What a session asked for, and the answer that it got.
pub fn kept(root: &Joined, caller: &str, operation: &str) -> Result<Option<Value>> {
    let kept = root
        .journal()
        .read_with(|tx| receipt(tx, caller, operation))?;
    Ok(kept.map(|(_, done)| done))
}

fn receipt(tx: &Transaction<'_>, caller: &str, operation: &str) -> Result<Option<(String, Value)>> {
    let kept: Option<(String, String)> = tx
        .query_row(
            "SELECT digest,receipt FROM agent_operations WHERE caller=? AND operation=?",
            (caller, key(operation)),
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    kept.map(|(digest, receipt)| Ok((digest, serde_json::from_str(&receipt)?)))
        .transpose()
}
