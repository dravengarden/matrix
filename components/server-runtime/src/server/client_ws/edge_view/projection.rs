//! Wire projection. Until the rest of the session row moves, the Hub still
//! supplies the order, worker metadata and sessions it owns.
use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result, ensure};

use crate::{
    actor_ledger::Ledger,
    core::{Hub, Outbound, SessionMeta, WorkOwner},
    product_auth::ProductPrincipal,
    server::session_actor,
    session_rows,
};

pub(super) struct Snapshot {
    pub receipt: u64,
    pub watermark: u64,
    pub global: Option<super::global::Projection>,
    pub(super) list: Vec<SessionMeta>,
    queue: Option<Outbound>,
    generations: HashMap<String, u64>,
}

fn visible(meta: &SessionMeta, principal: &ProductPrincipal) -> bool {
    !meta.is_orchestrated_child()
        && meta
            .execution_binding
            .as_ref()
            .is_none_or(|binding| binding.automation_run().is_none())
        && matrix_server_auth::server::principal_can_see_session_meta(principal, meta)
}

impl Snapshot {
    pub fn read(
        ledger: &Ledger,
        hub: &Hub,
        scope: &str,
        principal: &ProductPrincipal,
        open: Option<&str>,
    ) -> Result<Self> {
        let (mut list, watermark) = hub.session_list_for_client_with_seq(|p| principal.can_see(p));
        list.retain(|meta| visible(meta, principal));
        ledger.read(|db| {
            // Ledger::read supplies a read-only connection, not a transaction.
            let tx = db.unchecked_transaction()?;
            let receipt =
                tx.query_row("SELECT coalesce(max(receipt),0) FROM log", [], |r| r.get(0))?;
            let owned: HashSet<_> = session_rows::owned(&tx)?
                .into_iter()
                .map(|(id, _)| id)
                .collect();
            // A Store copy from before the birth may lack the row entirely.
            // Do not silently turn that absence into a removal on the wire.
            for id in &owned {
                ensure!(
                    hub.work_owner(id) == WorkOwner::Actor,
                    "session ownership disagrees"
                );
            }
            let mut generations = HashMap::new();
            let mut queue = None;
            for meta in &mut list {
                let id = meta.id.as_str();
                let selected = open == Some(id);
                let owner = hub.work_owner(id);
                if !owned.contains(id) {
                    ensure!(
                        owner == WorkOwner::Hub || hub.is_left_out(id),
                        "missing actor ownership"
                    );
                    if selected && owner == WorkOwner::Hub {
                        queue = hub.queue_resync_for(id, |row| {
                            row.owner_user_id == meta.owner_user_id && visible(row, principal)
                        });
                    }
                    continue;
                }
                ensure!(owner == WorkOwner::Actor, "session ownership disagrees");
                let generation = session_rows::generation(&tx, id)?
                    .filter(|n| *n > 0)
                    .context("missing generation")?;
                let (version, bytes): (u64, Vec<u8>) = tx.query_row(
                    "SELECT l.receipt,a.state FROM actors a JOIN log l USING(actor,revision)
                     WHERE a.actor=?1 AND a.owner_scope=?2
                     AND NOT EXISTS(SELECT 1 FROM deleted WHERE actor=a.actor)",
                    (format!("session:{id}"), scope),
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;
                let (view, rows) = session_actor::read_projection(
                    &tx,
                    ledger.cas(),
                    id,
                    generation,
                    serde_json::from_slice(&bytes)?,
                    selected,
                )?;
                generations.insert(id.to_owned(), generation);
                if let Some(title) = view.settings.title {
                    meta.title = title;
                }
                meta.paused = view.paused;
                meta.next_schedule_ms = view.schedules.into_iter().min();
                if let Some(rows) = rows {
                    queue = Some(
                        rows.client_snapshot(id, version)
                            .context("missing row text")?,
                    );
                }
            }
            Ok(Self {
                receipt,
                global: None,
                watermark,
                list,
                queue,
                generations,
            })
        })
    }

    pub fn bootstrap(&self) -> Vec<Outbound> {
        let mut frames = vec![Outbound::Sessions {
            sessions: self.list.clone(),
        }];
        frames.extend(self.queue.clone());
        if let Some(global) = &self.global {
            frames.extend(global.bootstrap());
        }
        frames
    }

    /// Never replay private rows across a change of audience or ownership.
    pub fn compatible(&self, old: &Self) -> bool {
        if let (Some(global), Some(prior)) = (&self.global, &old.global)
            && !global.compatible(prior)
        {
            return false;
        }
        if self.generations != old.generations {
            return false;
        }
        let owners: HashMap<_, _> = self
            .list
            .iter()
            .map(|m| (&m.id, m.owner_user_id.as_deref()))
            .collect();
        old.list
            .iter()
            .all(|m| owners.get(&m.id).copied() == Some(m.owner_user_id.as_deref()))
    }

    pub fn changes(&self, old: &Self, deltas: bool) -> Result<Vec<Outbound>> {
        let before: HashMap<_, _> = old.list.iter().map(|m| (&m.id, m)).collect();
        let after: HashSet<_> = self.list.iter().map(|m| &m.id).collect();
        let mut frames = Vec::new();
        let mut order = Vec::new();
        for m in &old.list {
            if after.contains(&m.id) {
                order.push(&m.id);
            } else {
                frames.push(Outbound::SessionRemoved {
                    session_id: m.id.clone(),
                });
            }
        }
        for m in &self.list {
            if let Some(prior) = before.get(&m.id) {
                if serde_json::to_value(prior)? == serde_json::to_value(m)? {
                    continue;
                }
            } else {
                order.push(&m.id);
            }
            frames.push(Outbound::SessionUpdated {
                session: Box::new(m.clone()),
            });
        }
        if (!deltas && !frames.is_empty()) || order.into_iter().ne(self.list.iter().map(|m| &m.id))
        {
            frames = vec![Outbound::Sessions {
                sessions: self.list.clone(),
            }];
        }
        if let Some(mut next) = self.queue.clone() {
            if let (
                Some(Outbound::SyncPatch {
                    value, confirmed, ..
                }),
                Outbound::SyncPatch {
                    value: new,
                    confirmed: ids,
                    resync,
                    ..
                },
            ) = (&old.queue, &mut next)
            {
                if self.generations == old.generations && value == new && confirmed == ids {
                    return Ok(frames);
                }
                *resync = self.generations != old.generations;
            }
            frames.push(next);
        }
        Ok(frames)
    }
}
