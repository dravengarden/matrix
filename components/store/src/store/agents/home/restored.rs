//! The main Store and the ledger from different backups.
//!
//! The ledger commits every change first and remembers the last writes of each
//! owner. The main Store has the ID of the last one it knows. If the ledger
//! remembers that write, with the same rows after it, the main Store is only
//! older: nothing is lost by following the ledger. The IDs matter, because
//! equal rows alone can also come from a later time. Anything else is newer or
//! from another line. Then nobody gets an answer from either, until a person
//! has seen what each choice loses and has chosen. Which file was restored,
//! `file_origin` tells.
use super::{
    place::Catalog,
    rows::{Cell, Domain, StoredRow},
};
use crate::{
    actor_ledger::Ledger,
    store::{
        DomainPlace, StorageBackend, Store,
        agents::home::rows::CatalogTables,
        ledger_place::{Home, main},
        observed_sql as sql,
    },
};
use anyhow::{Context as _, Result, anyhow, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, atomic::Ordering::SeqCst},
};

/// The code that a refused prompt shows.
const CODE: &str = "catalog_differs_after_restore";
const ADVICE: &str = "the Agents in the main Store and in the ledger are from different times. \
     Nothing starts until a person has chosen: `matrix operator home-domains` shows both";

/// Which rows go on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keep {
    Main,
    Home,
}

/// Agent, revision and number of sessions that are bound to it.
type Uses = Vec<(String, i64, i64)>;

fn refusal() -> anyhow::Error {
    anyhow!(CODE).context(ADVICE)
}

/// Whether the main Store has a state that this ledger has gone through.
fn is_older(
    main: &Domain,
    home: &Domain,
    positions: &BTreeMap<String, String>,
    past: &[(String, String, String)],
) -> Result<bool> {
    let mut owners = main.owners()?;
    owners.extend(home.owners()?);
    for owner in owners {
        let copy = main.of(owner);
        if copy == home.of(owner) {
            continue;
        }
        let digest = copy.digest()?;
        let known = match positions.get(owner) {
            Some(at) => past
                .iter()
                .any(|(of, write, after)| of == owner && write == at && *after == digest),
            // Its first write has not arrived.
            None => copy.is_empty() && past.iter().any(|(of, ..)| of == owner),
        };
        if !known {
            return Ok(false);
        }
    }
    Ok(true)
}

fn text(cell: &Cell) -> Result<&str> {
    match cell {
        Cell::Text(text) => Ok(text),
        _ => bail!("unexpected column type"),
    }
}

fn number(cell: &Cell) -> Result<i64> {
    match cell {
        Cell::Number(number) => Ok(*number),
        _ => bail!("unexpected column type"),
    }
}

/// What a person has to know about one side.
#[derive(Default)]
struct Side<'a> {
    /// By owner and ID: name and current revision.
    agents: BTreeMap<(&'a str, &'a str), (&'a str, i64)>,
    /// By agent and revision: what defines it, with what is linked to it and
    /// so with its rights.
    revisions: BTreeMap<(&'a str, i64), BTreeSet<Vec<&'a Cell>>>,
    rows: BTreeSet<&'a StoredRow>,
}

impl<'a> Side<'a> {
    fn new(domain: &'a Domain) -> Result<Self> {
        let mut side = Self::default();
        let mut resources = BTreeMap::new();
        for row in domain.rows() {
            if row.0 == "core_catalog_resources" {
                resources.insert((row.1, &row.2[1], &row.2[2]), &row.2[4]);
            }
        }
        for row in domain.rows() {
            let cells = &row.2;
            match row.0 {
                "core_catalog_agents" => {
                    let head = (text(&cells[2])?, number(&cells[3])?);
                    side.agents
                        .insert((text(&cells[0])?, text(&cells[1])?), head);
                }
                "core_catalog_revisions" | "core_catalog_links" => {
                    let key = (text(&cells[1])?, number(&cells[2])?);
                    let mut part: Vec<_> = cells[3..].iter().collect();
                    if row.0 == "core_catalog_links" {
                        part.extend(resources.get(&(row.1, &cells[3], &cells[4])));
                    }
                    side.revisions.entry(key).or_default().insert(part);
                }
                _ => {}
            }
            side.rows.insert(row);
        }
        Ok(side)
    }

    /// How many sessions would lose the Agent they are bound to, or find
    /// another definition or other rights there.
    fn unbinds(&self, main: &Self, uses: &Uses) -> i64 {
        uses.iter()
            .filter(|(agent, revision, _)| {
                let key = (agent.as_str(), *revision);
                let own = self.revisions.get(&key);
                own.is_none()
                    || main
                        .revisions
                        .get(&key)
                        .is_some_and(|main| own != Some(main))
            })
            .map(|(_, _, count)| count)
            .sum()
    }

    /// What is gone if this side goes on instead of `other`. `main` is the
    /// side that the sessions were stored with.
    fn loses(&self, other: &Self, main: &Self, uses: &Uses) -> Value {
        let missing = other
            .agents
            .iter()
            .filter(|(id, _)| !self.agents.contains_key(*id));
        let older = other
            .agents
            .iter()
            .filter(|(id, head)| self.agents.get(*id).is_some_and(|own| own.1 < head.1));
        let list = |agents: &mut dyn Iterator<Item = (&(&str, &str), &(&str, i64))>| -> Vec<Value> {
            agents
                .map(|((_, id), (name, _))| json!({"id": id, "name": name}))
                .collect()
        };
        json!({
            "agents": list(&mut { missing }),
            "newer_revisions_of": list(&mut { older }),
            "rows": other.rows.difference(&self.rows).count(),
            "bound_sessions": self.unbinds(main, uses),
        })
    }
}

impl Catalog {
    pub(super) fn token(main: &Domain, home: &Domain) -> Result<String> {
        let both = format!("{}{}", main.digest()?, home.digest()?);
        Ok(crate::digest::hex_sha256(both.as_bytes()))
    }
}

impl Store {
    /// Before the first answer: do both belong together? Later changes of this
    /// process keep it so.
    pub(super) async fn check_catalog(&self, home: &Arc<Home>) -> Result<()> {
        let catalog = &self.moved.catalog;
        let _turn = catalog.turn.lock().await;
        if catalog.checked.load(SeqCst) {
            return Ok(());
        }
        if catalog.differs.load(SeqCst) {
            return Err(refusal());
        }
        let (rows, past) = home
            .read::<CatalogTables, _>(|db| Ok((Domain::read(db)?, super::rows::past(db)?)))
            .await?;
        let main = self.main_catalog().await?;
        let positions = self.catalog_positions().await?;
        // Another move brought the ledger's rows, so neither is an older state of the
        // other one, also if the rows are equal.
        let of_one_move = self.is_of_last_move::<CatalogTables>(home).await?;
        let mut follows = of_one_move && main == rows;
        if of_one_move && !follows && is_older(&main, &rows, &positions, &past)? {
            let uses = self.agent_uses().await?;
            let old = Side::new(&main)?;
            follows = Side::new(&rows)?.unbinds(&old, &uses) == 0;
        }
        if follows {
            // The repair also notes the last write in the copy.
            catalog.behind.store(true, SeqCst);
            catalog.checked.store(true, SeqCst);
            return Ok(());
        }
        catalog.differs.store(true, SeqCst);
        tracing::error!(
            main_rows = main.len(),
            ledger_rows = rows.len(),
            files = %self.origins().report(),
            "the catalogs of the main Store and of the ledger differ; both are refused"
        );
        Err(refusal())
    }

    async fn agent_uses(&self) -> Result<Uses> {
        Ok(main!(self, db, {
            sql::query_as(
                "SELECT agent_id,agent_revision,COUNT(DISTINCT session_id) FROM session_agents \
                 WHERE agent_id IS NOT NULL AND agent_revision IS NOT NULL \
                 GROUP BY agent_id,agent_revision",
            )
            .fetch_all(&db.pool)
            .await?
        }))
    }

    /// What a person has to choose from, `None` while there is nothing to
    /// choose. `accept` stands for exactly these rows.
    ///
    /// # Errors
    /// When one of the two cannot be read.
    pub async fn catalog_difference(&self) -> Result<Option<Value>> {
        let catalog = &self.moved.catalog;
        let place = self.catalog_domain_place().await;
        if place == DomainPlace::Lost {
            let main = self.main_catalog().await?;
            return Ok(Some(json!({
                "accept": Catalog::token(&main, &Domain::default())?,
                "files": self.origins().report(),
                "home": null,
                "main": {"rows": main.len()},
            })));
        }
        if place != DomainPlace::Home || !catalog.differs.load(SeqCst) {
            return Ok(None);
        }
        let stay = self.stay::<CatalogTables>().await?;
        let home = stay.home().context("the catalog is not in the ledger")?;
        let rows = home.read::<CatalogTables, _>(Domain::read).await?;
        let (main, uses) = (self.main_catalog().await?, self.agent_uses().await?);
        let (old, new) = (Side::new(&main)?, Side::new(&rows)?);
        Ok(Some(json!({
            "accept": Catalog::token(&main, &rows)?,
            "files": self.origins().report(),
            "home": {"rows": rows.len(), "loses": new.loses(&old, &old, &uses)},
            "main": {"rows": main.len(), "loses": old.loses(&new, &old, &uses)},
        })))
    }

    /// Go on with one of two catalogs that do not belong together. `accept` is
    /// what `catalog_difference` said, so nobody chooses without having seen it.
    ///
    /// # Errors
    /// When the rows are not those, or a session would lose what it is bound
    /// to. Nothing has changed then.
    pub async fn settle_catalog(&self, ledger: &Ledger, keep: Keep, accept: &str) -> Result<()> {
        let catalog = &self.moved.catalog;
        let difference = self
            .catalog_difference()
            .await?
            .context("the catalogs do not differ")?;
        ensure!(
            difference["accept"] == accept,
            "the catalogs have changed; look at them again"
        );
        let side = match keep {
            Keep::Main => &difference["main"],
            Keep::Home => &difference["home"],
        };
        ensure!(!side.is_null(), "the ledger has no catalog");
        let sessions = side["loses"]["bound_sessions"].as_i64().unwrap_or(0);
        ensure!(
            sessions == 0,
            "{sessions} sessions are bound to Agents that would be lost; \
             restore the main Store and the ledger from the same backup"
        );
        if self.catalog_domain_place().await == DomainPlace::Lost {
            return self.leave_lost_domain::<CatalogTables>().await;
        }
        if keep == Keep::Home {
            let stay = self.stay::<CatalogTables>().await?;
            let home = stay.home().context("the catalog is not in the ledger")?;
            let _turn = catalog.turn.lock().await;
            // First, so that a start after a crash goes on with this ledger or asks again.
            self.take_generation::<CatalogTables>(home).await?;
            Box::pin(self.repair_catalog(home)).await?;
            catalog.checked.store(true, SeqCst);
            catalog.differs.store(false, SeqCst);
        } else {
            {
                let stay = self.stay::<CatalogTables>().await?;
                let home = stay.home().context("the catalog is not in the ledger")?;
                home.write::<CatalogTables, _>(super::rows::forget_owed)
                    .await?;
            }
            self.fence_catalog().await?;
            *catalog.keep_main.lock() = Some(accept.to_owned());
            let left = Box::pin(self.return_domain::<CatalogTables>(ledger)).await;
            *catalog.keep_main.lock() = None;
            left?;
            catalog.unfinished.lock().clear();
            catalog.behind.store(false, SeqCst);
            catalog.differs.store(false, SeqCst);
        }
        self.index_catalog_rows().await?;
        self.follow_all_defaults().await
    }
}
