//! The main Store and the ledger from different backups.
//!
//! A pinned document goes, or loses its session, when its session is purged.
//! That a session is missing does not prove a purge: the main Store can be an
//! older copy, which has never heard of it. The main Store notes each purge in
//! `session_purges`. If the ledger has documents of a session that is missing
//! without such a note, nobody gets an answer until a person has seen which
//! documents would go, and has accepted it or has restored matching files.
use std::{
    collections::BTreeMap,
    sync::{Arc, atomic::Ordering::SeqCst},
};

use anyhow::{Context as _, Result, anyhow, ensure};
use serde_json::{Value, json};

use super::{
    SessionPinnedDoc,
    home::{PinTables, count_of, documents},
    rules::Command,
};
use crate::store::{
    DomainPlace, Store,
    ledger_place::{Home, Stay},
};

pub const CODE: &str = "pins_differ_after_restore";
const ADVICE: &str = "the pinned documents in the ledger belong to sessions that the main Store \
     does not know. Nothing is removed until a person has chosen: `matrix operator home-domains` \
     shows them";

fn refusal() -> anyhow::Error {
    anyhow!(CODE).context(ADVICE)
}

/// Every document of a session that is missing without a purge, sorted.
async fn strays(store: &Store, home: &Arc<Home>) -> Result<Vec<SessionPinnedDoc>> {
    let mut docs = home
        .read::<PinTables, _>(|db| documents(db, "WHERE session IS NOT NULL ORDER BY id", []))
        .await?;
    let sessions = docs.iter().filter_map(|doc| doc.session_id.clone());
    let unknown = store.missing_sessions(sessions.collect()).await?.unknown;
    docs.retain(|doc| {
        let session = doc.session_id.as_ref();
        session.is_some_and(|session| unknown.contains(session))
    });
    Ok(docs)
}

fn token(strays: &[SessionPinnedDoc]) -> Result<String> {
    Ok(crate::digest::hex_sha256(&serde_json::to_vec(strays)?))
}

impl Store {
    /// Where the pinned documents are, if their sessions belong to this main
    /// Store.
    ///
    /// # Errors
    /// Like `stay`, and [`CODE`] until a person has chosen.
    pub(super) async fn stay_with_pins(&self) -> Result<Stay<'_>> {
        let place = self.stay::<PinTables>().await?;
        if let Some(home) = place.home() {
            self.check_pins(home).await?;
        }
        Ok(place)
    }

    /// Before the first answer. Later purges of this process leave their note.
    async fn check_pins(&self, home: &Arc<Home>) -> Result<()> {
        let pins = &self.moved.pins;
        if pins.checked.load(SeqCst) {
            return Ok(());
        }
        let _turn = pins.turn.lock().await;
        if pins.checked.load(SeqCst) {
            return Ok(());
        }
        if pins.differ.load(SeqCst) {
            return Err(refusal());
        }
        let strays = strays(self, home).await?;
        if strays.is_empty() {
            pins.checked.store(true, SeqCst);
            return Ok(());
        }
        pins.differ.store(true, SeqCst);
        tracing::error!(
            documents = strays.len(),
            files = %self.origins().report(),
            "pinned documents belong to sessions that the main Store does not know; all are refused"
        );
        Err(refusal())
    }

    /// What a person has to choose about, `None` while there is nothing to
    /// choose. `accept` stands for exactly these documents.
    ///
    /// # Errors
    /// When one of the two cannot be read.
    pub async fn pins_difference(&self) -> Result<Option<Value>> {
        let pins = &self.moved.pins;
        if self.pins_place().await != DomainPlace::Home || !pins.differ.load(SeqCst) {
            return Ok(None);
        }
        let place = self.stay::<PinTables>().await?;
        let home = place.home().context("the ledger has no pinned documents")?;
        let strays = strays(self, home).await?;
        let shown = strays.iter().map(|doc| {
            json!({
                "id": doc.id,
                "owner": doc.owner_user_id,
                "session": doc.session_id,
                "title": doc.title,
                // It stays in the sidebar, without its session.
                "stays": doc.promoted_to_sidebar,
            })
        });
        Ok(Some(json!({
            "accept": token(&strays)?,
            "files": self.origins().report(),
            "documents": shown.collect::<Vec<_>>(),
        })))
    }

    /// Take those sessions for purged: their documents go, and those in the
    /// sidebar stay without a session. `accept` is what `pins_difference` said.
    ///
    /// # Errors
    /// When those are not the documents any more, or an actor cannot write. It
    /// can be repeated with what `pins_difference` says then.
    pub async fn settle_pins(&self, accept: &str) -> Result<()> {
        let pins = &self.moved.pins;
        let place = self.stay::<PinTables>().await?;
        let home = place.home().context("the ledger has no pinned documents")?;
        let _turn = pins.turn.lock().await;
        ensure!(
            pins.differ.load(SeqCst),
            "the pinned documents do not differ"
        );
        let strays = strays(self, home).await?;
        ensure!(
            token(&strays)? == accept,
            "the pinned documents have changed; look at them again"
        );
        let mut owners = BTreeMap::<String, Vec<String>>::new();
        for doc in strays {
            let sessions = owners.entry(doc.owner_user_id).or_default();
            sessions.extend(doc.session_id.filter(|session| !sessions.contains(session)));
        }
        for (owner, sessions) in owners {
            let now_ms = chrono::Utc::now().timestamp_millis();
            let command = Command::PinForget { sessions, now_ms };
            count_of(&pins.command(&owner, command).await?)?;
        }
        pins.checked.store(true, SeqCst);
        pins.differ.store(false, SeqCst);
        Ok(())
    }
}
