//! What one change makes of an owner's rows in the ledger. The rules are those
//! of the SQL tables, `agents/rules.rs` and `policy_profiles/rules.rs`. The
//! caller decides first, on what it read, and the actor again on the committed
//! rows. Whatever is not in the rows comes with the change: new IDs, the
//! approval, and what the caller read in other tables.
use super::rows::{Entry, Head, Link, RouteRow, Rows};
use crate::store::{
    agents::{PrivateRevision, replacement, rules, stable::configuration},
    automations::PRIVATE_REVISIONS,
    policy_profiles::{
        catalog::{seed_id, skill},
        pins::{self, Bound},
        registry::{Resource, Selection, projection, resource_document},
        rules::{self as resources, Adoption},
        snapshot::canonical,
    },
    portolan::{agent_projection, routes, tombstone},
    reader_floor::{AgentRevision, Route, RouteOverlay},
};
use anyhow::{Context as _, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// The database's own answer where a row must exist.
fn no_row() -> anyhow::Error {
    sqlx::Error::RowNotFound.into()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
pub enum Change {
    Agent(Box<AgentWrite>),
    /// Revisions that only automations use.
    Private {
        agent: String,
        rows: Vec<PrivateRevision>,
    },
    /// Name `head` for good, and make the others its aliases.
    Consolidate {
        slug: String,
        head: String,
        revision: i64,
        aliases: Vec<(String, i64)>,
        /// The definitions the caller compared, by agent.
        definitions: BTreeMap<String, AgentRevision>,
    },
    Resource {
        resource: Box<Resource>,
        expected: Option<(String, i64)>,
        archive: bool,
    },
    Route {
        id: String,
        route: Route,
    },
    NarrowRoute(Box<Narrowed>),
    Replace(Box<Replaced>),
    /// The rows that older agents lack, and the built-in Skills. `resources`
    /// come from sessions, each with its source.
    Seed {
        resources: Vec<(Resource, String)>,
    },
    /// Bind one revision from before the registries, if it has no profile.
    Backfill {
        agent: String,
        revision: i64,
    },
    /// The profile that follows the defaults of a provider.
    Defaults {
        id: String,
        resource: Box<Resource>,
        expected: i64,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentWrite {
    pub id: String,
    pub name: String,
    pub definition: AgentRevision,
    /// The revision it changes, and whether that ends the agent. None for a
    /// new agent.
    pub edit: Option<(i64, bool)>,
    pub generation_key: Option<String>,
    pub slug: Option<String>,
    pub selections: Option<Vec<Selection>>,
    pub private: Vec<PrivateRevision>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Narrowed {
    pub id: String,
    pub expected: i64,
    pub selected: Vec<String>,
    pub overlay: Option<RouteOverlay>,
    pub pin_heads: bool,
    pub pins: BTreeMap<String, u64>,
    pub from_agent: bool,
    /// The caller has the confirmation of the owner.
    pub privileged: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Replaced {
    pub adopt: bool,
    pub source: String,
    pub id: String,
    pub name: String,
    pub slug: String,
    pub operation: String,
    pub digest: String,
    pub definition: AgentRevision,
    pub private: Vec<PrivateRevision>,
    pub staged: Vec<String>,
    pub selected: replacement::Selection,
    pub revision: i64,
    pub aliases: BTreeMap<String, i64>,
    pub routes: BTreeMap<String, i64>,
}

/// What a change needs from outside the rows.
pub trait Outside {
    /// A new ID with this prefix.
    ///
    /// # Errors
    /// When the command does not carry enough of them.
    fn id(&mut self, prefix: &str) -> Result<String>;
    /// Ask for the approval of exactly this adoption.
    ///
    /// # Errors
    /// Without it.
    fn approved(&mut self, agent: &str, expected: i64, set: &[Selection]) -> Result<()>;
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Done {
    /// The new revision, the ID and revision of a resource, or the receipt.
    pub value: Value,
    /// What the journal records, in its order.
    pub documents: Vec<String>,
}

impl Rows {
    /// Make `change`. After an error the rows are not to be stored.
    ///
    /// # Errors
    /// When the rules or the present rows refuse it.
    pub fn decide(
        &mut self,
        owner: &str,
        change: &Change,
        outside: &mut dyn Outside,
    ) -> Result<Done> {
        match change {
            Change::Agent(write) => self.agent(owner, write, outside),
            Change::Private { agent, rows } => {
                self.private_revisions(agent, rows, outside)?;
                Ok(Done::default())
            }
            Change::Consolidate {
                slug,
                head,
                revision,
                aliases,
                definitions,
            } => self.consolidate(slug, (head, *revision), aliases, definitions),
            Change::Resource {
                resource,
                expected,
                archive,
            } => {
                let expected = expected.as_ref().map(|(id, n)| (id.as_str(), *n));
                resources::appendable(owner, resource, expected, *archive)?;
                let (id, revision) = self.append(resource, expected, *archive, outside)?;
                Ok(Done {
                    documents: vec![resource_document(&id, revision, *archive, resource)?],
                    value: json!([id, revision]),
                })
            }
            Change::Route { id, route } => self.save_route(id, route),
            Change::NarrowRoute(change) => self.narrow_route(change),
            Change::Replace(change) => self.replace(owner, change, outside),
            Change::Backfill { agent, revision } => {
                self.backfill(Some((agent, *revision)), outside)?;
                Ok(Done::default())
            }
            Change::Defaults {
                id,
                resource,
                expected,
            } => {
                let (id, revision) =
                    self.append(resource, Some((id, *expected)), false, outside)?;
                Ok(Done {
                    value: json!([id, revision]),
                    documents: Vec::new(),
                })
            }
            Change::Seed { resources } => {
                self.backfill(None, outside)?;
                self.seed(owner, resources)?;
                Ok(Done::default())
            }
        }
    }

    fn revision(&self, id: &str, revision: i64) -> Result<Option<AgentRevision>> {
        let Some((version, payload)) = self.revisions.get(&(id.to_owned(), revision)) else {
            return Ok(None);
        };
        AgentRevision::stored(*version, revision, payload).map(Some)
    }

    /// The pins of a revision, by kind and resource.
    pub(super) fn bound(&self, agent: &str, revision: i64) -> Result<Vec<Bound>> {
        let mut found = Vec::new();
        for kind in super::rows::KINDS {
            for ((_, _, _, id), link) in self.links_of(kind, agent, revision) {
                let row = self
                    .resources
                    .get(&(kind, id.clone(), link.resource_revision));
                let Some(row) = row.filter(|row| row.schema_version == 1) else {
                    continue;
                };
                found.push(pins::decode((
                    id.clone(),
                    link.resource_revision,
                    link.constraints.clone(),
                    row.payload.clone(),
                    row.digest.clone(),
                ))?);
            }
        }
        Ok(found)
    }

    fn links_of(
        &self,
        kind: &'static str,
        agent: &str,
        revision: i64,
    ) -> impl Iterator<Item = (&(&'static str, String, i64, String), &Link)> {
        let from = (kind, agent.to_owned(), revision, String::new());
        let of = agent.to_owned();
        self.links
            .range(from..)
            .take_while(move |((k, a, n, _), _)| *k == kind && *a == of && *n == revision)
    }

    fn newest(&self, kind: &'static str, id: &str) -> Option<(i64, &Entry)> {
        let id = id.to_owned();
        self.resources
            .range((kind, id.clone(), 0)..=(kind, id, i64::MAX))
            .next_back()
            .map(|((_, _, revision), row)| (*revision, row))
    }

    fn append(
        &mut self,
        resource: &Resource,
        head: Option<(&str, i64)>,
        archive: bool,
        outside: &mut dyn Outside,
    ) -> Result<(String, i64)> {
        let (kind, prefix) = resource.table();
        let (id, expected) = match head {
            Some((id, revision)) => (id.to_owned(), revision),
            None => (outside.id(prefix)?, 0),
        };
        let revision = expected.checked_add(1).context("revision exhausted")?;
        let newest = self.newest(kind, &id);
        ensure!(
            newest.map_or(0, |(revision, _)| revision) == expected
                && newest.is_none_or(|(_, row)| !row.archived),
            "resource_conflict"
        );
        let (digest, payload) = resource.payload()?;
        self.resources.insert(
            (kind, id.clone(), revision),
            Entry {
                schema_version: 1,
                payload,
                digest,
                archived: archive,
            },
        );
        Ok((id, revision))
    }

    fn link(
        &mut self,
        kind: &'static str,
        agent: &str,
        number: i64,
        pin: &Selection,
    ) -> Result<()> {
        let link = Link {
            resource_revision: pin.revision,
            constraints: pin.constraints.as_ref().map(canonical).transpose()?,
        };
        let key = (kind, agent.to_owned(), number, pin.id.clone());
        ensure!(self.links.insert(key, link).is_none(), "resource_conflict");
        Ok(())
    }

    fn adopt(
        &mut self,
        agent: &str,
        number: i64,
        d: &AgentRevision,
        set: &[Selection],
        outside: &mut dyn Outside,
    ) -> Result<()> {
        let previous = self.bound(agent, number - 1)?;
        let mut adoption = Adoption::new(d, &previous)?;
        for pin in set {
            let kind = resources::table_of(pin)?;
            let newest = self.newest(kind, &pin.id).map(|(revision, _)| revision);
            let row = self
                .resources
                .get(&(kind, pin.id.clone(), pin.revision))
                .filter(|row| {
                    row.schema_version == 1
                        && (adoption.keeps(pin) || !row.archived && newest == Some(pin.revision))
                })
                .context("resource_conflict")?;
            let (payload, digest) = (row.payload.clone(), row.digest.clone());
            adoption.add(pin, payload, digest, || {
                outside.approved(agent, number - 1, set)
            })?;
            self.link(kind, agent, number, pin)?;
        }
        adoption.finish(d, agent)
    }

    /// Others use the profiles of this revision, or they have moved on.
    fn shares_profiles(&self, agent: &str, revision: i64) -> bool {
        const KIND: &str = "policy_profiles";
        let links: Vec<_> = self.links_of(KIND, agent, revision).collect();
        links.len() > 1
            || links.iter().any(|((_, _, _, id), link)| {
                link.constraints.is_some()
                    || self.used_by_others(id, agent)
                    || self
                        .newest(KIND, id)
                        .is_some_and(|(newest, _)| newest > link.resource_revision)
            })
    }

    fn used_by_others(&self, profile: &str, agent: &str) -> bool {
        self.links.keys().any(|(kind, other, _, id)| {
            *kind == "policy_profiles" && id == profile && other != agent
        })
    }

    /// Bind the revision `number` to what its definition names, and take over
    /// the pins of the revision before it.
    fn index(
        &mut self,
        agent: &str,
        number: i64,
        d: &AgentRevision,
        outside: &mut dyn Outside,
    ) -> Result<Vec<String>> {
        const PROFILES: &str = "policy_profiles";
        let mut documents = Vec::new();
        let edited = number > 1 && number < PRIVATE_REVISIONS;
        let (mut previous, mut carried) = (Vec::new(), false);
        let before = (agent.to_owned(), number - 1);
        if let Some((_, payload)) = self.revisions.get(&before).filter(|_| edited) {
            let old: AgentRevision = serde_json::from_str(payload)?;
            previous = self.bound(agent, number - 1)?;
            resources::complete(&old, &previous)?;
            if self.shares_profiles(agent, number - 1) {
                resources::keeps_profile(&old, d)?;
                let links: Vec<_> = self
                    .links_of(PROFILES, agent, number - 1)
                    .map(|((_, _, _, id), link)| (id.clone(), link.clone()))
                    .collect();
                for (id, link) in links {
                    let key = (PROFILES, agent.to_owned(), number, id);
                    self.links.insert(key, link);
                }
                carried = true;
            }
        }
        for resource in projection(d) {
            let (kind, _) = resource.table();
            if carried && kind == PROFILES {
                continue;
            }
            if let Some(pin) = resources::kept(&resource, &previous, d, agent)? {
                self.link(kind, agent, number, pin)?;
                continue;
            }
            let own = self
                .links_of(PROFILES, agent, number - 1)
                .find(|((_, _, _, id), link)| {
                    edited
                        && kind == PROFILES
                        && link.constraints.is_none()
                        && !self.used_by_others(id, agent)
                })
                .map(|((_, _, _, id), link)| (id.clone(), link.resource_revision));
            let head = own.as_ref().map(|(id, revision)| (id.as_str(), *revision));
            let (id, revision) = self.append(&resource, head, false, outside)?;
            if matches!(
                resource,
                Resource::Profile(_) | Resource::Skill(_) | Resource::Mcp(_)
            ) {
                documents.push(resource_document(&id, revision, false, &resource)?);
            }
            let pin = Selection {
                id,
                revision,
                constraints: None,
            };
            self.link(kind, agent, number, &pin)?;
        }
        Ok(documents)
    }

    fn new_revision(&mut self, agent: &str, number: i64, payload: String) -> Result<()> {
        ensure!(self.agents.contains_key(agent), "agent_not_found");
        let key = (agent.to_owned(), number);
        let old = self.revisions.insert(key, (1, payload));
        ensure!(old.is_none(), "agent_conflict");
        Ok(())
    }

    fn private_revisions(
        &mut self,
        agent: &str,
        rows: &[PrivateRevision],
        outside: &mut dyn Outside,
    ) -> Result<()> {
        for row in rows {
            ensure!(row.number >= PRIVATE_REVISIONS, "revision exhausted");
            let payload = serde_json::to_string(&row.definition)?;
            self.new_revision(agent, row.number, payload)?;
            self.index(agent, row.number, &row.definition, outside)?;
        }
        Ok(())
    }

    /// Name, slug and key belong to one agent each.
    fn keep_agent(&mut self, id: &str, head: Head) -> Result<()> {
        let taken = self.agents.iter().any(|(other, row)| {
            other != id
                && (row.name == head.name
                    || row.slug.is_some() && row.slug == head.slug
                    || row.generation_key.is_some() && row.generation_key == head.generation_key)
        });
        ensure!(!taken, "agent_conflict");
        self.agents.insert(id.to_owned(), head);
        Ok(())
    }

    fn agent(
        &mut self,
        owner: &str,
        write: &AgentWrite,
        outside: &mut dyn Outside,
    ) -> Result<Done> {
        let AgentWrite { id, definition, .. } = write;
        rules::validate_name(owner, &write.name)?;
        definition.validate()?;
        let mut guarded = false;
        if let Some((expected, _)) = write.edit {
            let prior = self.revision(id, expected)?.context("agent_conflict")?;
            guarded = rules::keeps_identity(&prior, definition)?;
        }
        let set = write.selections.as_deref();
        let payload = rules::revision_payload(definition, guarded, set)?;
        let revision = rules::next_revision(write.edit)?;
        let model = definition.model.as_str().map(String::from);
        let archive = write.edit.is_some_and(|(_, archive)| archive);
        if let Some((expected, _)) = write.edit {
            if archive {
                let members = self.routes.values().map(|route| &route.agent_ids);
                rules::no_route_uses(id, members)?;
            }
            let aliased = self
                .agents
                .values()
                .any(|a| a.alias_of.as_ref() == Some(id));
            let mut head = self
                .agents
                .get(id)
                .filter(|head| {
                    head.current_revision == expected
                        && !head.archived
                        && head.alias_of.is_none()
                        && !(archive && aliased)
                })
                .context("agent_conflict")?
                .clone();
            head.name.clone_from(&write.name);
            (head.current_revision, head.archived) = (revision, archive);
            head.model_override = model;
            head.slug = write.slug.clone().or(head.slug);
            self.keep_agent(id, head)?;
        } else {
            ensure!(!self.agents.contains_key(id), "agent_conflict");
            let head = Head {
                name: write.name.clone(),
                current_revision: 1,
                archived: false,
                generation_key: write.generation_key.clone(),
                slug: write.slug.clone(),
                alias_of: None,
                model_override: model,
            };
            self.keep_agent(id, head)?;
        }
        self.new_revision(id, revision, payload)?;
        let added = if let Some(set) = set {
            self.adopt(id, revision, definition, set, outside)?;
            Vec::new()
        } else {
            self.index(id, revision, definition, outside)?
        };
        self.private_revisions(id, &write.private, outside)?;
        let mut documents = vec![if archive {
            tombstone("agents", id)
        } else {
            self.document(id, &write.name, definition)?
        }];
        documents.extend(added);
        Ok(Done {
            value: json!(revision),
            documents,
        })
    }

    /// The journal's text of an agent, with the pins of its head.
    fn document(&self, id: &str, name: &str, d: &AgentRevision) -> Result<String> {
        let head = self.agents.get(id).context("agent_not_found")?;
        let pins = self.bound(id, head.current_revision)?;
        pins::bound_document(&agent_projection(id, name, d)?, &pins)
    }

    fn consolidate(
        &mut self,
        slug: &str,
        (id, revision): (&str, i64),
        aliases: &[(String, i64)],
        definitions: &BTreeMap<String, AgentRevision>,
    ) -> Result<Done> {
        let mut head = self
            .agents
            .get(id)
            .filter(|head| {
                head.current_revision == revision
                    && !head.archived
                    && head.slug.as_deref().is_none_or(|old| old == slug)
            })
            .context("agent_conflict")?
            .clone();
        head.slug = Some(slug.into());
        self.keep_agent(id, head)?;
        let mut documents = Vec::new();
        let same = |id: &str| definitions.get(id).map(configuration);
        for (alias, revision) in aliases {
            ensure!(
                alias != id && same(alias).is_some() && same(alias) == same(id),
                "agent_conflict"
            );
            let points_here = |row: &Head| row.alias_of.as_ref() == Some(alias);
            ensure!(!self.agents.values().any(points_here), "agent_conflict");
            let row = self
                .agents
                .get_mut(alias)
                .filter(|row| {
                    row.current_revision == *revision && !row.archived && row.slug.is_none()
                })
                .context("agent_conflict")?;
            (row.archived, row.alias_of) = (true, Some(id.into()));
            documents.push(tombstone("agents", alias));
        }
        Ok(Done {
            value: Value::Null,
            documents,
        })
    }

    fn save_route(&mut self, id: &str, route: &Route) -> Result<Done> {
        rules::valid_route(route)?;
        let next = route.revision.checked_add(1).context("agent_conflict")?;
        for key in &route.agent_ids {
            let current = self
                .agents
                .get(key)
                .filter(|head| !head.archived && head.alias_of.is_none())
                .context("agent_not_found")?
                .current_revision;
            let pin = match &route.pins {
                Some(pins) => *pins.get(key).context("missing_pin")?,
                None => current,
            };
            let row = self.revisions.get(&(key.clone(), pin));
            ensure!(
                row.is_some_and(|(schema, _)| *schema == 1) && pin <= current,
                "invalid_pin"
            );
        }
        let stored = self.routes.get(id);
        ensure!(
            stored.map_or(0, |row| row.revision) == route.revision
                && stored.is_none_or(|row| matches!(row.schema_version, 1 | 2)),
            "agent_conflict"
        );
        let overlay = route
            .overlay
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        let documents = vec![routes::document(id, &route.agent_ids, overlay.as_deref())?];
        let row = RouteRow {
            role: route.role.clone(),
            class: route.class.clone(),
            schema_version: if overlay.is_some() { 2 } else { 1 },
            agent_ids: serde_json::to_string(&route.agent_ids)?,
            revision: next,
            pinned_revisions: route.pins.as_ref().map(serde_json::to_string).transpose()?,
            overlay,
        };
        self.routes.insert(id.to_owned(), row);
        Ok(Done {
            value: json!(next),
            documents,
        })
    }

    fn narrow_route(&mut self, change: &Narrowed) -> Result<Done> {
        ensure!(!change.privileged || !change.from_agent, "owner required");
        let mut row = self
            .routes
            .get(&change.id)
            .filter(|row| row.revision == change.expected && matches!(row.schema_version, 1 | 2))
            .ok_or_else(no_row)?
            .clone();
        row.revision += 1;
        let before: Vec<String> = serde_json::from_str(&row.agent_ids)?;
        ensure!(
            rules::narrowing(&before, &change.selected),
            "route widening"
        );
        ensure!(!change.pin_heads || !change.from_agent, "owner required");
        let pinned = row.pinned_revisions.as_deref();
        let previous: Option<BTreeMap<String, i64>> =
            pinned.map(serde_json::from_str).transpose()?;
        let mut pins = BTreeMap::new();
        for id in &change.selected {
            let head = self.agents.get(id).filter(|head| !head.archived);
            let head = head.ok_or_else(no_row)?.current_revision;
            let old = previous.as_ref().and_then(|pins| pins.get(id)).copied();
            let pin = old.filter(|_| !change.pin_heads).unwrap_or(head);
            ensure!(
                self.revisions.contains_key(&(id.clone(), pin)),
                "dangling route pin"
            );
            ensure!(
                change.pins.get(&format!("agents/{id}")) == Some(&u64::try_from(pin)?),
                "route pin changed"
            );
            pins.insert(id, pin);
        }
        ensure!(
            pins.len() == change.selected.len(),
            "duplicate route candidate"
        );
        row.agent_ids = serde_json::to_string(&change.selected)?;
        row.pinned_revisions = Some(serde_json::to_string(&pins)?);
        if let Some(overlay) = &change.overlay {
            overlay.validate()?;
            rules::narrows_overlay(row.overlay.as_deref(), overlay, change.privileged)?;
            row.overlay = Some(serde_json::to_string(overlay)?);
            row.schema_version = 2;
        }
        let document = routes::document(&change.id, &change.selected, row.overlay.as_deref())?;
        self.routes.insert(change.id.clone(), row);
        Ok(Done {
            value: Value::Null,
            documents: vec![document],
        })
    }

    /// The caller has checked the slug, the account and the folders with their
    /// revisions, which any change of a folder raises.
    fn replace(
        &mut self,
        owner: &str,
        change: &Replaced,
        outside: &mut dyn Outside,
    ) -> Result<Done> {
        if let Some((digest, receipt)) = self.replacements.get(&change.operation) {
            ensure!(*digest == change.digest, "agent_conflict");
            return Ok(Done {
                value: serde_json::from_str(receipt)?,
                documents: Vec::new(),
            });
        }
        let Replaced {
            source,
            id,
            definition,
            ..
        } = change;
        definition.validate()?;
        rules::validate_name(owner, &change.name)?;
        self.unchanged_source(change)?;
        let mut documents = Vec::new();
        if change.adopt {
            let head = self.agents.get(id).filter(|head| {
                id != source
                    && head.current_revision == 1
                    && head.generation_key.is_some()
                    && !head.archived
                    && head.alias_of.is_none()
                    && head.slug.as_ref() == Some(&change.slug)
                    && head.name == change.name
            });
            ensure!(
                head.is_some() && self.revision(id, 1)?.as_ref() == Some(definition),
                "agent_conflict"
            );
        } else {
            ensure!(!self.agents.contains_key(id), "agent_conflict");
            let head = Head {
                name: change.name.clone(),
                current_revision: 1,
                archived: false,
                generation_key: None,
                slug: Some(change.slug.clone()),
                alias_of: None,
                model_override: definition.model.as_str().map(String::from),
            };
            self.keep_agent(id, head)?;
            self.new_revision(id, 1, serde_json::to_string(definition)?)?;
            let added = self.index(id, 1, definition, outside)?;
            documents.push(self.document(id, &change.name, definition)?);
            documents.extend(added);
        }
        for key in &change.selected.routes {
            let row = self.routes.get_mut(key).filter(|row| {
                change.routes.get(key) == Some(&row.revision) && matches!(row.schema_version, 1 | 2)
            });
            let row = row.context("agent_conflict")?;
            let pins = row.pinned_revisions.as_deref();
            let (ids, pins) = rules::replaced_member(&row.agent_ids, pins, source, id)?;
            row.revision += 1;
            row.agent_ids = serde_json::to_string(&ids)?;
            row.pinned_revisions = pins.as_ref().map(serde_json::to_string).transpose()?;
            documents.push(routes::document(key, &ids, row.overlay.as_deref())?);
        }
        self.private_revisions(id, &change.private, outside)?;
        let value = replacement::receipt(
            change.adopt,
            id,
            &change.slug,
            &change.operation,
            &change.selected,
            &change.staged,
        );
        let row = (change.digest.clone(), value.to_string());
        self.replacements.insert(change.operation.clone(), row);
        Ok(Done { value, documents })
    }

    /// The agent to replace, its aliases and its routes are what the person saw.
    fn unchanged_source(&self, change: &Replaced) -> Result<()> {
        let source = &change.source;
        let head = self.agents.get(source).filter(|head| !head.archived);
        let aliases = self
            .agents
            .iter()
            .filter(|(_, row)| row.alias_of.as_ref() == Some(source))
            .map(|(id, row)| (id.clone(), row.current_revision))
            .collect();
        let mut routes = BTreeMap::new();
        for (id, row) in &self.routes {
            let members: Vec<String> = serde_json::from_str(&row.agent_ids)?;
            if members.contains(source) {
                routes.insert(id.clone(), row.revision);
            }
        }
        ensure!(
            head.is_some_and(|head| head.current_revision == change.revision)
                && change.aliases == aliases
                && change.routes == routes,
            "agent_conflict"
        );
        Ok(())
    }

    /// Bind each revision that has no profile, as from before the registries.
    fn backfill(&mut self, only: Option<(&String, i64)>, outside: &mut dyn Outside) -> Result<()> {
        let missing: Vec<_> = self
            .revisions
            .iter()
            .filter(|((agent, number), (schema, _))| {
                *schema == 1
                    && only.is_none_or(|only| only == (agent, *number))
                    && self
                        .links_of("policy_profiles", agent, *number)
                        .next()
                        .is_none()
            })
            .map(|(key, (_, payload))| (key.clone(), payload.clone()))
            .collect();
        for ((agent, number), payload) in missing {
            let Ok(d) = serde_json::from_str::<AgentRevision>(&payload) else {
                continue;
            };
            if d.validate().is_ok() {
                self.index(&agent, number, &d, outside)?;
            }
        }
        Ok(())
    }

    fn seed(&mut self, owner: &str, more: &[(Resource, String)]) -> Result<()> {
        use crate::store::preferences::skills::catalog::SKILLS;
        let runtimes: BTreeSet<String> = self
            .revisions
            .values()
            .filter(|(schema, _)| *schema == 1)
            .filter_map(|(_, payload)| serde_json::from_str::<AgentRevision>(payload).ok())
            .filter(|d| d.validate().is_ok())
            .map(|d| d.runtime)
            .collect();
        let built_in = runtimes.iter().flat_map(|runtime| {
            SKILLS
                .iter()
                .map(move |def| (skill(def.id, runtime), def.digest()))
        });
        for (resource, source) in built_in.chain(more.iter().cloned()) {
            let (digest, payload) = resource.payload()?;
            let (kind, prefix) = resource.table();
            let id = seed_id(owner, &source, &digest, prefix)?;
            let row = self
                .resources
                .entry((kind, id, 1))
                .or_insert_with(|| Entry {
                    schema_version: 1,
                    payload,
                    digest: digest.clone(),
                    archived: false,
                });
            ensure!(row.digest == digest, "catalog identity conflict");
        }
        Ok(())
    }
}
