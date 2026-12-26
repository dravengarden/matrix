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
use super::rows::{Cell, Domain, StoredRow};
use crate::{
    actor_ledger::CoreTx,
    store::{
        StorageBackend, Store,
        agents::home::rows::CatalogTables,
        ledger_place::{ANOTHER_MOVE, Home, Keep, Settle, main},
        observed_sql as sql,
    },
};
use anyhow::{Result, anyhow, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, atomic::Ordering::SeqCst},
};

/// The code that a refused prompt shows.
const CODE: &str = "catalog_differs_after_restore";
const ADVICE: &str = "the Agents in the main Store and in the ledger are from different times. \
     Nothing starts until a person has chosen: `matrix operator home-domains` shows both";

/// Why the catalog is closed. The mark can be that of the ledger's move.
pub(super) const DIFFERS: &str =
    "the main Store and the Home ledger have catalogs from different times";

/// Agent, revision and number of sessions that are bound to it.
type Uses = Vec<(String, i64, i64)>;

pub(super) fn refusal() -> anyhow::Error {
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
                // What the main Store does not have either is not lost now.
                let main = main.revisions.get(&key);
                main.is_some() && own != main
            })
            .map(|(_, _, count)| count)
            .sum()
    }
}

/// The Agents that `domain` lacks or has in an older revision, each once, and the rows.
fn lost_from<'a>(joined: &Side<'_>, sides: impl Iterator<Item = Side<'a>>) -> Value {
    let (mut missing, mut older) = (BTreeMap::new(), BTreeMap::new());
    let mut rows = BTreeSet::new();
    for side in sides {
        for ((owner, id), (name, revision)) in &side.agents {
            let shown = || json!({"id": id, "name": name});
            match joined.agents.get(&(*owner, *id)) {
                None => drop(missing.insert((*owner, *id), shown())),
                Some(own) if own.1 < *revision => {
                    older.insert((*owner, *id), shown());
                }
                Some(_) => {}
            }
        }
        rows.extend(side.rows.difference(&joined.rows).copied());
    }
    json!({
        "agents": missing.into_values().collect::<Vec<_>>(),
        "newer_revisions_of": older.into_values().collect::<Vec<_>>(),
        "rows": rows.len(),
    })
}

/// The sessions of the main Store, and its catalog, which they were stored with.
pub(in crate::store) struct Bound {
    uses: Uses,
    main: Domain,
}

impl Bound {
    /// How many sessions would lose the Agent they are bound to, or find another
    /// definition or other rights there. Never one if the main Store goes on.
    fn unbinds(&self, joined: &Domain) -> Result<i64> {
        let main = Side::new(&self.main)?;
        Ok(Side::new(joined)?.unbinds(&main, &self.uses))
    }
}

/// Neither side changes: the rows of one owner belong together. So nothing of the main
/// Store is written if it goes on.
impl Settle for CatalogTables {
    type With = Bound;

    const AFTER: &'static str = "No session loses the Agent it is bound to, and none starts by \
         itself. Read the Agents, and send the waiting prompts by hand.";

    /// The main Store can always go on. The ledger cannot if a session of the main Store is
    /// bound to something that it lacks.
    fn join(kept: Domain, _other: Option<&Domain>, bound: &Bound) -> Result<Domain> {
        let sessions = bound.unbinds(&kept)?;
        ensure!(
            sessions == 0,
            "{sessions} sessions are bound to Agents that would be lost; go on with the main \
             Store, or restore it and the ledger from the same backup"
        );
        Ok(kept)
    }

    fn facts(rows: &Domain) -> Value {
        rows.len().into()
    }

    fn loses(joined: &Domain, sides: &[&Domain]) -> Value {
        let lost = || {
            let sides = sides.iter().map(|side| Side::new(side));
            let sides = sides.collect::<Result<Vec<_>>>()?;
            anyhow::Ok(lost_from(&Side::new(joined)?, sides.into_iter()))
        };
        // Rows of another kind, which `read` refuses.
        lost().unwrap_or_else(|error| format!("{error:#}").into())
    }

    fn change_main(
        _: &mut sqlx::SqliteConnection,
        _: &Domain,
    ) -> impl Future<Output = Result<()>> + Send {
        std::future::ready(Err(anyhow!("a choice changes no Agent of the main Store")))
    }

    fn clear(tx: &CoreTx<'_, Self>) -> Result<()> {
        // What the ledger owes belongs to its own rows.
        super::rows::forget_owed(tx)?;
        Domain::clear(tx)
    }

    /// A person has decided what `check_catalog` asks. The copy has not followed yet.
    fn settled(store: &Store, keep: Keep) {
        let catalog = &store.moved.catalog;
        catalog.checked.store(keep == Keep::Home, SeqCst);
        catalog.behind.store(keep == Keep::Home, SeqCst);
        if keep == Keep::Main {
            catalog.unfinished.lock().clear();
        }
    }
}

impl Store {
    /// Before the first answer: do both belong together? Later changes of this
    /// process keep it so.
    pub(super) async fn check_catalog(&self, home: &Arc<Home>) -> Result<bool> {
        let catalog = &self.moved.catalog;
        let _turn = catalog.turn.lock().await;
        if catalog.checked.load(SeqCst) {
            return Ok(true);
        }
        let (rows, past) = home
            .read::<CatalogTables, _>(|db| Ok((Domain::read(db)?, super::rows::past(db)?)))
            .await?;
        let main = self.main_catalog().await?;
        let positions = self.catalog_positions().await?;
        let mut follows = main == rows;
        if !follows && is_older(&main, &rows, &positions, &past)? {
            let uses = self.agent_uses().await?;
            let old = Side::new(&main)?;
            follows = Side::new(&rows)?.unbinds(&old, &uses) == 0;
        }
        if follows {
            // The repair also notes the last write in the copy.
            catalog.behind.store(true, SeqCst);
            catalog.checked.store(true, SeqCst);
            return Ok(true);
        }
        tracing::error!(
            main_rows = main.len(),
            ledger_rows = rows.len(),
            files = %self.origins().report(),
            "the catalogs of the main Store and of the ledger differ; both are refused"
        );
        Ok(false)
    }

    /// What a refused prompt shows if the two do not belong together. `None` if the
    /// catalog is there, or closed for another reason.
    pub(super) async fn catalog_refusal(&self) -> Option<anyhow::Error> {
        let reason = self.why_closed::<CatalogTables>().await?;
        [DIFFERS, ANOTHER_MOVE].contains(&&*reason).then(refusal)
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

    async fn bound(&self) -> Result<Bound> {
        Ok(Bound {
            uses: self.agent_uses().await?,
            main: self.main_catalog().await?,
        })
    }

    /// What a person has to choose from, `None` while there is nothing to
    /// choose. `accept` stands for exactly these rows.
    ///
    /// # Errors
    /// When one of the two cannot be read.
    pub async fn catalog_difference(&self) -> Result<Option<Value>> {
        if self.is_available::<CatalogTables>().await {
            return Ok(None);
        }
        let bound = self.bound().await?;
        let Some(mut shown) = self.doubt::<CatalogTables>(&bound).await? else {
            return Ok(None);
        };
        if let Some(home) = self.rows_in_ledger::<CatalogTables>().await? {
            // Also if it is refused because of the sessions.
            shown["home"]["loses"] = CatalogTables::loses(&home, &[&bound.main]);
            shown["home"]["loses"]["bound_sessions"] = bound.unbinds(&home)?.into();
            shown["main"]["loses"]["bound_sessions"] = 0.into();
        }
        Ok(Some(shown))
    }

    /// Go on with one of two catalogs that do not belong together. `accept` is
    /// what `catalog_difference` said, so nobody chooses without having seen it.
    ///
    /// # Errors
    /// When the rows are not those, or a session would lose what it is bound
    /// to. Nothing has changed then.
    pub async fn settle_catalog(&self, keep: Keep, accept: &str) -> Result<()> {
        let bound = self.bound().await?;
        Box::pin(self.settle::<CatalogTables>(keep, accept, &bound)).await?;
        drop(Box::pin(self.catalog_copy()).await?);
        self.index_catalog_rows().await?;
        self.follow_all_defaults().await
    }
}
