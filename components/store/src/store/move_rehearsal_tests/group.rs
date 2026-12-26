use super::{Answer, DomainPlace, Trial};
use crate::store::{
    ImageReader,
    by_session::SessionDomain,
    ledger_place::{Back, Domain},
    plugin_journals,
    quota_admission::{Group, Location},
    session_context_home::ContextTables,
    session_widgets::home::WidgetTables,
    small_homes::{Assignments, Proofs, Receipts},
    subagent_events::home::Observations,
    usage::home::Usage,
};

struct Formats<D>(std::marker::PhantomData<D>);
impl<D: SessionDomain> Formats<D> {
    const SESSION: &'static [u32] = &[D::FORMAT];
}
impl<D: Domain> Formats<D> {
    const WHOLE: &'static [u32] = &[D::FORMAT];
}

impl Trial {
    pub(super) async fn group(&self, name: &str) -> Answer {
        let (store, ledger, home, floor, action) = (
            &self.store,
            &self.ledger,
            &self.step.home,
            &self.step.floor,
            self.step.action.as_str(),
        );
        let forward = action == "forward";
        match name {
            "screens" => self.screens().await,
            "assignments" => self.by_session::<Assignments>().await,
            "observations" => self.by_session::<Observations>().await,
            "context" => self.by_session::<ContextTables>().await,
            "proofs" => self.evidence::<Proofs>().await,
            "duplicates" => self.evidence::<Receipts>().await,
            "usage" => {
                let side = store.drill_usage(home, ledger, floor, action).await?;
                if forward && side == DomainPlace::Home {
                    return Ok("already");
                }
                self.check::<Usage>().await
            }
            "widgets" => {
                let side = store.locate_widgets(home, ledger).await?;
                if forward && side == DomainPlace::Home {
                    return Ok("already");
                }
                if forward {
                    store
                        .move_domain::<WidgetTables>(
                            home,
                            ledger,
                            floor,
                            Formats::<WidgetTables>::WHOLE,
                        )
                        .await?;
                }
                if action == "back" {
                    store.return_widgets(ledger).await?;
                }
                self.check::<WidgetTables>().await
            }
            "images" => {
                let reader = ImageReader::open(store, ledger, home).await?;
                if forward && reader.in_home() {
                    return Ok("already");
                }
                if forward || action == "back" {
                    ImageReader::drill(store, ledger, home, floor, forward).await?;
                }
                Ok(if ImageReader::open(store, ledger, home).await?.in_home() {
                    "home"
                } else {
                    "main"
                })
            }
            "journals" => {
                plugin_journals::read(store, ledger).await?;
                if forward && store.place_of::<plugin_journals::Tables>().await == DomainPlace::Home
                {
                    return Ok("already");
                }
                plugin_journals::drill(store, ledger, floor, action).await?;
                self.check::<plugin_journals::Tables>().await
            }
            "resets" | "admission" => {
                let group = if name == "resets" {
                    Group::Resets
                } else {
                    Group::Admission
                };
                let side = group.locate(store, ledger).await?;
                if forward && matches!(side, Location::Home(_)) {
                    return Ok("already");
                }
                group.drill(store, ledger, home, floor, action).await?;
                Ok(match group.locate(store, ledger).await? {
                    Location::Home(_) => "home",
                    Location::Main => "main",
                })
            }
            _ => Ok("unsupported"),
        }
    }

    async fn evidence<D: Back>(&self) -> Answer {
        let s = &self.store;
        let side = self.locate::<D>().await?;
        match (side, self.step.action.as_str()) {
            (DomainPlace::Lost | DomainPlace::Unreadable, _) => return Ok("refused"),
            (DomainPlace::Home, "forward") => return Ok("already"),
            (DomainPlace::Main, "forward") => {
                s.move_domain::<D>(
                    &self.step.home,
                    &self.ledger,
                    &self.step.floor,
                    Formats::<D>::WHOLE,
                )
                .await?;
            }
            (DomainPlace::Home, "back") => {
                let back = s.go_back::<D>().await?;
                s.return_together(vec![back], &self.ledger, D::condition(s).await?)
                    .await?;
            }
            _ => {}
        }
        self.check::<D>().await
    }

    async fn by_session<D: SessionDomain>(&self) -> Answer {
        let s = &self.store;
        s.connect_by_session(&self.ledger, &self.step.home);
        let action = self.step.action.as_str();
        let forward = action == "forward";
        let ids = if forward {
            s.session_ids().await?
        } else {
            self.step.remembered()?
        };
        let mut moved = vec![];
        let mut places = std::collections::BTreeSet::new();
        for id in ids {
            if forward && s.sessions_stay().await.side_of::<D>(&id).await?.is_some() {
                continue;
            }
            if forward || action == "back" {
                s.move_one_session::<D>(&id, forward, &self.step.floor, Formats::<D>::SESSION)
                    .await?;
                if forward {
                    moved.push(id.clone());
                    self.step.remember(&moved)?;
                }
            }
            let stay = s.sessions_stay().await;
            let place = match stay.side_of::<D>(&id).await {
                Ok(Some(here)) => {
                    let mut db = s.sqlite().pool.acquire().await?;
                    let main = D::read_main(&mut db, &id).await?;
                    if here.rows(D::read).await? == main {
                        "home"
                    } else {
                        "different"
                    }
                }
                Ok(None) => "main",
                Err(_) if action == "older" => "refused",
                Err(e) => return Err(e),
            };
            places.insert(place);
        }
        Ok(match places.len() {
            0 => "empty",
            1 => *places.first().unwrap(),
            _ => "partial",
        })
    }
}

impl Trial {
    async fn screens(&self) -> Answer {
        use crate::{
            actor_ledger::{WriteClass, records::Tables},
            store::preferences::screen_records as screen,
        };
        let s = &self.store;
        let l = &self.ledger;
        let path = self.step.root.join("roster-screens");
        let action = self.step.action.as_str();
        s.locate_preferences(Some(self.step.home.clone()), Some(self.step.floor.clone()))
            .await?;
        if action == "forward" {
            let documents = s.preference_documents(Some("about")).await?;
            if documents.is_empty() {
                return Ok("empty");
            }
            l.install_core::<Tables>()?;
            let heads = l
                .core::<Tables, _>(WriteClass::Control, move |tx| {
                    let mut heads = vec![];
                    for (owner, body) in documents {
                        let generation = screen::forward(tx, &owner, "drill-forward", None)?;
                        anyhow::ensure!(
                            screen::read(tx, &owner, &generation)?.as_ref() == Some(&body),
                            "different"
                        );
                        heads.push((owner, generation));
                    }
                    Ok(heads)
                })
                .await?;
            std::fs::write(path, serde_json::to_vec(&(true, heads))?)?;
            return Ok("home");
        }
        let (active, heads): (bool, Vec<(String, String)>) =
            serde_json::from_slice(&std::fs::read(&path)?)?;
        if action == "back" {
            let restored = l
                .core::<Tables, _>(WriteClass::Control, move |tx| {
                    heads
                        .into_iter()
                        .map(|(owner, generation)| {
                            let returned = screen::back(tx, &owner, "drill-back", &generation)?;
                            Ok((owner, returned))
                        })
                        .collect::<anyhow::Result<Vec<_>>>()
                })
                .await?;
            std::fs::write(path, serde_json::to_vec(&(false, restored))?)?;
            return Ok("main");
        }
        let current = s.preference_documents(Some("about")).await?;
        let result = l.read(|db| {
            anyhow::ensure!(heads.len() == current.len(), "different");
            for ((owner, generation), (id, body)) in heads.iter().zip(current) {
                anyhow::ensure!(owner == &id, "different");
                if active {
                    anyhow::ensure!(
                        screen::read(db, owner, generation)? == Some(body),
                        "different"
                    );
                } else {
                    screen::returned(db, owner, generation)?;
                }
            }
            Ok(())
        });
        result?;
        Ok(if active { "home" } else { "main" })
    }
}
