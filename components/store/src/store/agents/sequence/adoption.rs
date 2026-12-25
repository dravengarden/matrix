//! Adopting resources asks a person when a pin allows more, and a replacement
//! can adopt an agent that is already there. A refusal of either writes nothing.
use super::{
    tests::{postgres, store},
    *,
};
use crate::store::policy_profiles::registry::Selection;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

pub(super) const OWNER: &str = OWNERS[0];
const PATCH: Purpose = Purpose::AgentPatch {
    admission_revision: 1,
};

/// All readers, all rows, the folders and the approvals that were used.
async fn everything(store: &Store) -> Vec<String> {
    let mut lines = contents(store).await.unwrap();
    lines.extend(rows(store).await.unwrap());
    for query in [
        "SELECT id||'|'||folder_revision||'|'||defaults_json FROM session_folders ORDER BY id",
        "SELECT proof_id||'|'||operation_id||'|'||digest FROM portolan_approvals ORDER BY 1",
    ] {
        let found: Vec<String> = match &store.backend {
            StorageBackend::Postgres(db) => sql::query_scalar(query).fetch_all(&db.pool).await,
            StorageBackend::Sqlite(db) => sql::query_scalar(query).fetch_all(&db.pool).await,
        }
        .unwrap();
        lines.extend(found);
    }
    lines
}

/// Run `work` with an approval that is withdrawn after `valid` checks of it.
/// Returns how often it was checked.
pub(super) async fn approved<T>(
    purpose: Purpose,
    digest: &str,
    valid: usize,
    work: impl Future<Output = Result<T>>,
) -> (Result<T, String>, usize) {
    let checks = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&checks);
    let request = Request {
        purpose,
        session: login(OWNER),
        digest: digest.into(),
        proof: Some(format!("proof of {digest}")),
        proof_expires_ms: Some(FAR),
        registry_revision: Some(1),
        current: Box::new(move || seen.fetch_add(1, Ordering::Relaxed) < valid),
    };
    let result = authorized(request, work).await;
    let result = result.map_err(|error| error.to_string());
    (result, checks.load(Ordering::Relaxed))
}

pub(super) fn definition(account: usize) -> AgentRevision {
    let (runtime, backend, account) = ACCOUNTS[account];
    AgentRevision {
        account_id: account.into(),
        tools: vec!["skills.list".into()],
        ..draft(runtime, backend)
    }
}

/// An agent, and the pins of its profile, a new Skill and a new server.
async fn additions(store: &Store) -> (String, [Selection; 3]) {
    let d = definition(0);
    let id = store.create_agent(OWNER, "Adopts", &d, None).await.unwrap();
    let mut bound = store.agent_resources(OWNER, &id, 1).await.unwrap();
    let skill = Resource::Skill(Skill {
        catalog_id: "review".into(),
        summary: "text".into(),
        triggers: Names::new(),
        runtimes: ["codex".into()].into(),
        agents: None,
        requires: ["skills.list".into()].into(),
    });
    let server = Resource::Mcp(Server {
        name: "reports".into(),
        transport: Transport::Stdio,
        placement: Placement::Workspace,
        tools: ["list".into()].into(),
        sources: ["public".into()].into(),
    });
    let mut pins = Vec::new();
    for resource in [skill, server] {
        let made = store.append_resource_revision(OWNER, &resource, None, false);
        let (id, revision) = made.await.unwrap();
        pins.push(Selection {
            id,
            revision,
            constraints: None,
        });
    }
    let [skill, server] = pins.try_into().unwrap();
    (id, [bound.remove(0).selection, skill, server])
}

fn limited(pin: &Selection) -> Selection {
    Selection {
        constraints: Some(EffectivePolicy {
            sources: Some(Names::new()),
            ..Default::default()
        }),
        ..pin.clone()
    }
}

/// The transaction checks an approval twice before the first pin. So the third
/// check is the one for the first pin that allows more, the fourth the next.
const BEFORE: usize = 2;
/// Checks of an adoption that succeeds with two such pins.
const ASKED: usize = 7;

#[tokio::test]
async fn each_wider_pin_asks_for_the_approval_of_exactly_this_adoption() {
    let dir = tempfile::tempdir().unwrap();
    Box::pin(asks_for_each(&store(dir.path(), true).await)).await;
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL via just test-postgres"]
async fn postgres_each_wider_pin_asks_for_the_approval_of_exactly_this_adoption() {
    let dir = tempfile::tempdir().unwrap();
    Box::pin(asks_for_each(&postgres(dir.path(), true).await)).await;
}

async fn asks_for_each(store: &Store) {
    let (id, set) = additions(store).await;
    let [profile, skill, server] = set.clone();
    let digest = adoption_digest(OWNER, &id, 1, &set);
    let before = everything(store).await;

    let bare = store.adopt_resources(OWNER, &id, 1, &set).await;
    assert_eq!(bare.unwrap_err().to_string(), "step_up_required");
    assert_eq!(everything(store).await, before);

    // An approval of anything else, valid until the first pin and beyond.
    let reordered = [profile.clone(), server.clone(), skill.clone()];
    let narrowed = [profile.clone(), skill.clone(), limited(&server)];
    for (what, other) in [
        ("owner", adoption_digest(OWNERS[1], &id, 1, &set)),
        ("agent", adoption_digest(OWNER, "agt-other", 1, &set)),
        ("revision", adoption_digest(OWNER, &id, 2, &set)),
        ("order", adoption_digest(OWNER, &id, 1, &reordered)),
        ("limits", adoption_digest(OWNER, &id, 1, &narrowed)),
        ("fewer", adoption_digest(OWNER, &id, 1, &set[..2])),
    ] {
        let work = store.adopt_resources(OWNER, &id, 1, &set);
        let answer = approved(PATCH, &other, usize::MAX, work).await;
        assert_eq!(
            answer,
            (Err("step_up_required".into()), BEFORE + 1),
            "{what}"
        );
        assert_eq!(everything(store).await, before, "{what}");
    }
    // One for another kind of change. Only the pin itself checks it.
    let work = store.adopt_resources(OWNER, &id, 1, &set);
    let answer = approved(Purpose::Agent, &digest, usize::MAX, work).await;
    assert_eq!(answer, (Err("step_up_required".into()), 1));
    assert_eq!(everything(store).await, before);

    // The right one, withdrawn at each moment it is checked.
    for valid in 0..=BEFORE + 1 {
        let work = store.adopt_resources(OWNER, &id, 1, &set);
        let answer = approved(PATCH, &digest, valid, work).await;
        assert_eq!(answer, (Err("authorization changed".into()), valid + 1));
        assert_eq!(everything(store).await, before, "{valid}");
    }

    // Asked pin after pin, and for each before it is compared with the
    // definition: a Skill cannot have limits.
    let bad = limited(&skill);
    for (set, asked) in [
        ([profile.clone(), bad.clone(), server.clone()], BEFORE + 1),
        ([profile.clone(), server.clone(), bad], BEFORE + 2),
    ] {
        let bare = store.adopt_resources(OWNER, &id, 1, &set).await;
        assert_eq!(bare.unwrap_err().to_string(), "step_up_required");
        let digest = adoption_digest(OWNER, &id, 1, &set);
        let work = store.adopt_resources(OWNER, &id, 1, &set);
        let answer = approved(PATCH, &digest, usize::MAX, work).await;
        assert_eq!(answer, (Err("rollback_mismatch".into()), asked));
        assert_eq!(everything(store).await, before);
    }

    // No refusal used the approval up.
    let work = store.adopt_resources(OWNER, &id, 1, &set);
    let answer = approved(PATCH, &digest, usize::MAX, work).await;
    assert_eq!(answer, (Ok(2), ASKED));
    let bound = store.agent_resources(OWNER, &id, 2).await.unwrap();
    assert_eq!(bound.len(), set.len());

    // A pin that allows less needs none; the way back does.
    let less = store.adopt_resources(OWNER, &id, 2, &narrowed).await;
    assert_eq!(less.unwrap(), 3);
    let before = everything(store).await;
    let back = store.adopt_resources(OWNER, &id, 3, &set).await;
    assert_eq!(back.unwrap_err().to_string(), "step_up_required");
    assert_eq!(everything(store).await, before);
}

struct Move<'a> {
    source: &'a str,
    id: &'a str,
    name: &'a str,
    slug: &'a str,
    definition: AgentRevision,
    inputs: super::super::replacement::Inputs,
    selected: Chosen,
}

impl Move<'_> {
    async fn run(&self, store: &Store, operation: &str) -> Result<Value> {
        let replacement = Replacement {
            adopt: true,
            owner: OWNER,
            source: self.source,
            id: self.id,
            name: self.name,
            slug: self.slug,
            operation,
            digest: "digest",
            inputs: &self.inputs,
            selected: &self.selected,
            definition: &self.definition,
            private: &[],
            staged: &[],
        };
        store.replace_agent(replacement).await
    }
}

/// Recorded with the rules inside the transaction.
const ADOPTED: &str = "5d0ad96533be2152a51e52bdcc9c8e4f37b29e142ce207930b0879ba1ace687b";

#[tokio::test]
async fn a_replacement_adopts_an_agent_as_it_is_or_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let store = short_id::seeded(5, store(dir.path(), true)).await;
    let lines = short_id::seeded(6, Box::pin(replacements(&store))).await;
    let text = lines.join("\n");
    if let Some(dir) = std::env::var_os("CATALOG_ANSWERS") {
        std::fs::write(std::path::Path::new(&dir).join("adopted.txt"), &text).unwrap();
    }
    assert_eq!(crate::digest::hex_sha256(text.as_bytes()), ADOPTED);
}

/// A source that a folder and two routes use, and two agents that could take
/// its place, with their slugs. Only the first was made by the Controller.
async fn candidates(store: &Store) -> (String, String, [(String, String); 2]) {
    let d = definition(1);
    let first = definition(0);
    let source = store.create_agent(OWNER, "Source", &first, None);
    let source = source.await.unwrap();
    let mut made = Vec::new();
    for (name, key, suffix) in [
        ("Generated", Some("key-9"), ""),
        ("Manual", None, "-review"),
    ] {
        let id = store.create_agent(OWNER, name, &d, key).await.unwrap();
        let agent = store.agent(OWNER, &id).await.unwrap().unwrap();
        let (base, ..) = store.agent_identity(OWNER, &d).await.unwrap();
        let slug = format!("{base}{suffix}");
        let head = (id, agent);
        let named = store.consolidate_agents(OWNER, &slug, &head, &[]).await;
        named.unwrap();
        made.push((head.0, slug));
    }
    for (route, members) in [
        ("coder", vec![&source]),
        ("reviewer", vec![&source, &made[0].0]),
    ] {
        let agent_ids: Vec<String> = members.into_iter().cloned().collect();
        let route_row = Route {
            role: "coder".into(),
            class: "routine".into(),
            pins: Some(agent_ids.iter().map(|id| (id.clone(), 1)).collect()),
            agent_ids,
            revision: 0,
            overlay: None,
        };
        let work = store.save_agent_route(OWNER, route, &route_row);
        let (saved, _) = approved(Purpose::Agent, route, usize::MAX, work).await;
        saved.unwrap();
    }
    let folder = format!("one-{OWNER}");
    let set = store.translate_agent_folder(OWNER, &folder, &source).await;
    assert!(set.unwrap());
    (source, folder, made.try_into().unwrap())
}

async fn replacements(store: &Store) -> Vec<String> {
    let (source, folder, made) = candidates(store).await;
    let [(id, slug), (manual, manual_slug)] = made;
    let d = definition(1);

    let account = ACCOUNTS[1].2;
    let inputs = store.replacement_inputs(OWNER, &source, account).await;
    let inputs = inputs.unwrap();
    assert_eq!((inputs.folders.len(), inputs.routes.len()), (1, 2));
    let mut change = Move {
        source: &source,
        id: &id,
        name: "Generated",
        slug: &slug,
        definition: d,
        inputs,
        selected: Chosen {
            folders: vec![folder],
            routes: vec!["coder".into()],
            automations: vec![],
        },
    };
    let before = everything(store).await;
    macro_rules! refused {
        ($field:ident = $value:expr, $reason:literal) => {{
            let kept = std::mem::replace(&mut change.$field, $value);
            let answer = change.run(store, "adopt").await;
            assert_eq!(answer.unwrap_err().to_string(), $reason);
            assert_eq!(everything(store).await, before);
            change.$field = kept;
        }};
    }
    refused!(name = "Other", "agent_conflict");
    refused!(slug = "codex-other", "agent_conflict");
    refused!(id = "agt-none", "agent_conflict");
    refused!(id = &source, "agent_conflict");
    refused!(definition = definition(0), "agent_conflict");
    let routes = |routes: &[&str], folders: &[&str]| Chosen {
        folders: folders.iter().map(ToString::to_string).collect(),
        routes: routes.iter().map(ToString::to_string).collect(),
        automations: vec![],
    };
    // Its other member is the adopted agent itself.
    refused!(
        selected = routes(&["coder", "reviewer"], &[]),
        "duplicate_route_agent"
    );
    refused!(selected = routes(&["coder", "none"], &[]), "agent_conflict");
    refused!(selected = routes(&["coder"], &["none"]), "agent_conflict");
    change.inputs.registry += 1;
    refused!(name = "Generated", "agent_conflict");
    change.inputs.registry -= 1;
    // Not made by the Controller.
    (change.id, change.name, change.slug) = (&manual, "Manual", &manual_slug);
    refused!(name = "Manual", "agent_conflict");
    (change.id, change.name, change.slug) = (&id, "Generated", &slug);
    let work = change.run(store, "adopt");
    let (answer, _) = approved(Purpose::Agent, "other", usize::MAX, work).await;
    assert_eq!(answer.unwrap_err(), "invalid agent approval");
    assert_eq!(everything(store).await, before);

    let adopted = store.agent(OWNER, &id).await.unwrap();
    let work = change.run(store, "adopt");
    let (answer, _) = approved(Purpose::Agent, "digest", usize::MAX, work).await;
    let receipt = answer.unwrap();
    assert_eq!(receipt["adopted"], true);
    assert_eq!(receipt["id"], json!(id));
    assert_eq!(store.agent(OWNER, &id).await.unwrap(), adopted);
    assert!(store.agent_revision(OWNER, &id, 2).await.unwrap().is_none());
    let route = store.agent_route(OWNER, "coder").await.unwrap().unwrap();
    assert_eq!(route.agent_ids, [id.as_str()]);
    assert_eq!(route.pins, Some([(id.clone(), 1)].into()));
    // The trigger on folders counts this change too, so a preview from before
    // it is out of date.
    let moved = store.replacement_inputs(OWNER, &id, account).await.unwrap();
    let old = change
        .inputs
        .folders
        .iter()
        .map(|(id, n)| (id.clone(), n + 1));
    assert_eq!(moved.folders, old.collect());

    // The same operation again answers the same and writes nothing.
    let after = everything(store).await;
    assert_ne!(after, before);
    let again = change.run(store, "adopt").await.unwrap();
    assert_eq!(again, receipt);
    assert_eq!(everything(store).await, after);

    // An agent that was edited since is no longer the one that was confirmed.
    let next = AgentRevision {
        concurrency: 2,
        ..change.definition.clone()
    };
    let edit = store.revise_agent(OWNER, &id, 1, "Generated", &next, false);
    edit.await.unwrap();
    change.definition = next;
    let inputs = store.replacement_inputs(OWNER, &source, account).await;
    change.inputs = inputs.unwrap();
    change.selected = Chosen::default();
    let edited = everything(store).await;
    let answer = change.run(store, "adopt-edited").await;
    assert_eq!(answer.unwrap_err().to_string(), "agent_conflict");
    assert_eq!(everything(store).await, edited);
    edited
}

#[tokio::test]
async fn confirmed_blueprint_behind_writer() {
    let dir = tempfile::tempdir().unwrap();
    let store = store(dir.path(), true).await;
    let session = login(OWNER);
    let agent = store.agent(OWNER, "agt-old").await.unwrap().unwrap();
    let base = i64::try_from(store.portolan_history().await.unwrap().len()).unwrap();
    let change = AgentChange {
        id: "agt-old",
        expected: agent.current_revision,
        operation: "rename",
        session: None,
        commit: commit(OWNER, &session, true, base),
        fields: &json!({"name":"New name"}),
        defaults: &agent.definition,
    };
    let edit = store.revise_agent_blueprint(OWNER, change);
    let work = approved(Purpose::Blueprint, "plan", usize::MAX, edit);
    crate::store::fixtures::behind_writer(&store, Box::pin(work))
        .await
        .0
        .unwrap();
    assert_eq!(
        store.agent(OWNER, "agt-old").await.unwrap().unwrap().name,
        "New name"
    );
}

#[tokio::test]
async fn confirmed_route_behind_writer() {
    let dir = tempfile::tempdir().unwrap();
    let store = store(dir.path(), true).await;
    let session = login(OWNER);
    let route = store.agent_route(OWNER, "old").await.unwrap().unwrap();
    let base = i64::try_from(store.portolan_history().await.unwrap().len()).unwrap();
    let change = Change {
        id: "old",
        operation: "pin",
        session: None,
        expected: route.revision,
        commit: commit(OWNER, &session, true, base),
        selected: &route.agent_ids,
        overlay: None,
        privileged: true,
        pin_heads: true,
        pins: &BTreeMap::from([("agents/agt-old".to_owned(), 1)]),
    };
    let edit = store.revise_route(OWNER, change);
    let work = approved(Purpose::Blueprint, "plan", usize::MAX, edit);
    crate::store::fixtures::behind_writer(&store, Box::pin(work))
        .await
        .0
        .unwrap();
    assert_eq!(
        store.route_revision(OWNER, "old").await.unwrap(),
        route.revision + 1
    );
}
