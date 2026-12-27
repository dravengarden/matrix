//! One session that the server always refuses must not keep the rest out of the
//! archive, and a server in trouble must not look like such a session.
use crate::{
    Old, Refused,
    export::{NEWEST, Options, history_path},
    files::Files,
    now_ms, stop,
};
use anyhow::Result;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::PathBuf,
};

const TRIES: usize = 3;
pub const MOST_REFUSED: usize = 20;

/// Times of the refusals of a session's parts, from runs before it was readable.
type Tries = BTreeMap<String, Vec<u64>>;

pub struct Refusals<'a> {
    pub options: &'a Options,
    pub files: &'a Files,
    /// Sessions that the server should be able to show.
    pub others: Vec<String>,
    /// What is left out in this run, for a person.
    pub names: Vec<String>,
    /// Sessions of which nothing is in the archive.
    pub sessions: BTreeSet<String>,
}

impl Refusals<'_> {
    fn place(id: &str) -> String {
        format!("work/refused-{}", archive::digest(id.as_bytes()))
    }

    fn path(&self, id: &str) -> PathBuf {
        self.files.root.join(Self::place(id))
    }

    /// The session was read, so its count begins again.
    pub fn readable(&mut self, id: &str) -> Result<()> {
        match fs::remove_file(self.path(id)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }

    pub fn holds(&self, id: &str) -> bool {
        let part = format!("{id}: ");
        self.names.iter().any(|n| n == id || n.starts_with(&part))
    }

    /// Returns if the refused thing may be left out. Otherwise the run ends.
    pub async fn leave_out(
        &mut self,
        old: &mut Old,
        id: &str,
        part: &str,
        error: anyhow::Error,
    ) -> Result<()> {
        let status = match error.downcast_ref::<Refused>() {
            Some(Refused(status)) if *status >= 500 => *status,
            _ => return Err(error),
        };
        let name = if part.is_empty() {
            id.to_owned()
        } else {
            format!("{id}: {part}")
        };
        if self.names.contains(&name) {
            return Ok(());
        }
        if !self.options.allow_unreadable.contains(id) {
            let mut tries: Tries = fs::read(self.path(id))
                .ok()
                .and_then(|text| serde_json::from_slice(&text).ok())
                .unwrap_or_default();
            let times = tries.entry(part.to_owned()).or_default();
            let gap = self.options.try_gap.as_millis() as u64;
            if times.last().is_none_or(|t| now_ms() >= t + gap) {
                times.push(now_ms());
            }
            let count = times.len();
            self.files
                .write(&Self::place(id), &serde_json::to_vec(&tries)?)?;
            if count < TRIES {
                return stop(format!(
                    "the server refused {name} ({status}), try {count} of {TRIES}; run again after {} minutes, or allow it with --allow-unreadable {id}",
                    self.options.try_gap.as_secs() / 60
                ));
            }
        }
        if self.names.len() == MOST_REFUSED {
            return stop(format!(
                "the server refused more than {MOST_REFUSED} things"
            ));
        }
        if !self.answers_for_others(old, id).await? {
            return stop(format!(
                "the server refused {name} ({status}) and refuses others too"
            ));
        }
        eprintln!("left out, refused with {status}: {name}");
        self.names.push(name);
        Ok(())
    }

    /// At most three requests, with the usual pauses.
    async fn answers_for_others(&self, old: &mut Old, id: &str) -> Result<bool> {
        let fit: Vec<_> = self
            .others
            .iter()
            .filter(|other| {
                *other != id
                    && !self.options.allow_unreadable.contains(*other)
                    && !self.path(other).exists()
            })
            .collect();
        for other in fit.iter().step_by(fit.len().div_ceil(3).max(1)) {
            let target = format!("{}?before_seq={NEWEST}", history_path(other));
            match old.get(&target).await {
                Ok(Some(_)) => return Ok(true),
                Err(error) if !error.is::<Refused>() => return Err(error),
                _ => {}
            }
        }
        Ok(false)
    }
}
