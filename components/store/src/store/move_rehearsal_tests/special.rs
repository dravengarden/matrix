use super::{Answer, Arc, DomainPlace, Result, Trial};
use crate::store::{
    auth::file::{AuthFile, Place},
    fixtures::drill::belongs,
    ledger_place::says,
    library, preferences,
};
use crate::transcript::{
    import::{Gate, Handover, Moving, Pace, Returning, is_moved},
    sqlite::TranscriptTables,
};
use anyhow::bail;
use std::pin::Pin;

struct Offline;
type Reply<T> = Pin<Box<dyn Future<Output = Result<T>> + Send>>;

impl library::LibraryCommands for Offline {
    fn command(&self, _: library::rows::Command) -> Reply<library::rows::Reply> {
        Box::pin(async { bail!("offline") })
    }
    fn closed(&self) -> bool {
        true
    }
}
impl preferences::source::PreferenceCommands for Offline {
    fn command(&self, _: &str, _: preferences::rows::Command) -> Reply<preferences::rows::Reply> {
        Box::pin(async { bail!("offline") })
    }
}

impl Trial {
    pub(super) async fn special(&self, name: &str) -> Answer {
        let (s, home, ledger, floor) =
            (&self.store, &self.step.home, &self.ledger, &self.step.floor);
        let forward = self.step.action == "forward";
        let was_home = match name {
            "translations" => {
                s.drill_translations(ledger, false).await?;
                if s.translations.get().is_some() {
                    true
                } else if forward {
                    s.drill_translations(ledger, true).await?;
                    return Ok("home");
                } else {
                    false
                }
            }
            "auth" => {
                let main = self.step.root.join("main.sqlite");
                let file = AuthFile::beside(&main, s.origins());
                match file.locate()? {
                    Place::Main if forward => {
                        file.relocate()?;
                        return Ok("home");
                    }
                    Place::Main => false,
                    Place::File { .. } => true,
                    Place::Lost(_) => return Ok("refused"),
                }
            }
            "notifications" => {
                if s.notifications_are_in(ledger).await? {
                    true
                } else if forward {
                    s.note_notifications_moving().await?;
                    s.move_notifications_for_test(ledger, floor).await?;
                    s.note_notifications_moved(true).await?;
                    return Ok("home");
                } else {
                    false
                }
            }
            "preferences" => {
                s.locate_preferences(Some(home.clone()), Some(floor.clone()))
                    .await?;
                let mut before = s.preference_documents(None).await?;
                if ledger.read(|db| says(db, "core_preferences_moved"))? == Some(true) {
                    true
                } else if forward {
                    s.move_preferences_for_test(home, ledger, floor, Arc::new(Offline))
                        .await?;
                    let mut after = s.preference_documents(None).await?;
                    before.sort();
                    after.sort();
                    return Ok(if before == after { "home" } else { "different" });
                } else {
                    false
                }
            }
            "orders" | "library" => return self.library(name).await,
            _ if name.starts_with("transcripts-") => return self.transcripts(&name[12..]).await,
            _ => return self.group(name).await,
        };
        Ok(match (was_home, forward) {
            (true, true) => "already",
            (true, false) => "home",
            _ => "main",
        })
    }

    async fn library(&self, name: &str) -> Answer {
        let (s, home, ledger, floor) =
            (&self.store, &self.step.home, &self.ledger, &self.step.floor);
        let forward = self.step.action == "forward";
        let was_home = {
            s.locate_library(Some(home.clone()), Some(floor.clone()))
                .await?;
            if name == "orders" {
                if s.orders_lost().await.is_some() {
                    return Ok("refused");
                }
                if s.library_is_home().await {
                    true
                } else if forward {
                    let mut before = s.load_workspace_orders().await?;
                    s.move_library_for_test(ledger, floor, Arc::new(Offline))
                        .await?;
                    let mut after = s.load_workspace_orders().await?;
                    before.sort();
                    after.sort();
                    if before != after {
                        return Ok("different");
                    }
                    return Ok("home");
                } else {
                    false
                }
            } else if self.step.action == "back" {
                s.return_library(ledger).await?;
                return Ok("main");
            } else {
                match s.library_place().await {
                    DomainPlace::Home => true,
                    DomainPlace::Main if forward => {
                        s.move_library_contents_for_test(home, ledger, floor, Arc::new(Offline))
                            .await?;
                        return Ok("home");
                    }
                    DomainPlace::Main => false,
                    _ => return Ok("refused"),
                }
            }
        };
        Ok(match (was_home, forward) {
            (true, true) => "already",
            (true, false) => "home",
            _ => "main",
        })
    }

    async fn digest(&self, id: &str) -> Result<[u8; 32]> {
        use crate::store::transcripts::Find;
        use sha2::{Digest as _, Sha256};
        let mut reader = self.store.transcript(id).await?;
        let mut query = Find {
            limit: 256,
            bytes: 4 << 20,
            ..Default::default()
        };
        let mut digest = Sha256::new();
        loop {
            let rows = reader.find(&query).await?;
            if rows.is_empty() {
                break;
            }
            for row in rows {
                serde_json::to_writer(&mut digest, &(row.seq, row.at_ms, row.payload))?;
                query.range.start = row.seq + 1;
            }
        }
        Ok(digest.finalize().into())
    }

    async fn transcripts(&self, group: &str) -> Answer {
        let (s, l) = (&self.store, &self.ledger);
        s.locate_transcripts(self.step.home.clone()).await?;
        s.settle_transcript_marks().await?;
        let action = self.step.action.as_str();
        if action == "forward" {
            l.install_core::<TranscriptTables>()?;
            let mut ids = Vec::new();
            let mut skipped = false;
            let gate = Gate::new(self.step.floor.clone());
            for id in s.session_ids().await? {
                if !belongs(&s.transcript_providers(&id).await?, group)
                    || s.transcript_marked(&id).await?
                {
                    continue;
                }
                s.expect_ledger_images().await?;
                let expected = self.digest(&id).await?;
                let Ok(Some(mut moving)) = Moving::begin(&gate, s, l, &id).await else {
                    skipped = true;
                    continue;
                };
                moving.catch_up(None).await?;
                moving.seal(Handover::default(), 1).await?;
                std::fs::write(
                    self.step
                        .root
                        .join(format!("{}-{}", self.step.domain, ids.len())),
                    expected,
                )?;
                ids.push(id);
                self.step.remember(&ids)?;
            }
            return Ok(match (ids.is_empty(), skipped) {
                (true, true) => "ineligible transcript",
                (true, false) => "empty",
                (false, true) => "partial",
                _ => "home",
            });
        }
        let pace = Pace::default();
        let mut locations = std::collections::BTreeSet::new();
        for (index, id) in self.step.remembered()?.into_iter().enumerate() {
            if action == "back" {
                let Some(mut returning) = Returning::begin(&pace, s, l, &id).await? else {
                    return Ok("different");
                };
                returning.catch_up(None).await?;
                returning.settle().await?;
            }
            if s.transcript(&id).await.is_err() {
                locations.insert("refused");
                continue;
            }
            if action != "older"
                && self.digest(&id).await?.as_slice()
                    != std::fs::read(self.step.root.join(format!("{}-{index}", self.step.domain)))?
            {
                locations.insert("different");
                continue;
            }
            let marked = s.transcript_marked(&id).await?;
            let moved = l.read(|db| is_moved(db, &id))?;
            locations.insert(if moved != marked {
                "different"
            } else if moved {
                "home"
            } else {
                "main"
            });
        }
        Ok(if locations.len() == 1 {
            *locations.first().unwrap()
        } else {
            "partial"
        })
    }
}
