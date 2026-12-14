use super::*;
use crate::store::agents::stable::{configuration, restricted};

fn signed_default(state: &AccountsState, d: &AgentRevision) -> bool {
    let Ok(provider) = catalog::provider(state, &d.backend_id) else {
        return false;
    };
    let Ok(manifest) = catalog::account_manifest(state, &provider) else {
        return false;
    };
    manifest.configuration.presets.iter().any(|p| {
        p.is_default && catalog::preset(d) == Some(format!("{provider}/{}", p.id).as_str())
    })
}

/// Select only an unambiguous default. Saved slugs win over catalog changes.
pub(super) async fn reconcile(
    state: &AccountsState,
    owner: &str,
    write: bool,
) -> Result<(Vec<Value>, Vec<Value>)> {
    let db = state.store.as_ref().context("unavailable")?;
    let rows = db.agents(owner).await?;
    let generated: BTreeSet<_> = db.generated_agent_ids(owner).await?.into_iter().collect();
    let mut groups = BTreeMap::<String, Vec<_>>::new();
    let mut issues = vec![];
    let mut preview = vec![];
    let mut occupied = BTreeMap::new();
    for row in &rows {
        let (id, a) = row;
        if let Some(slug) = &a.slug {
            occupied.insert(slug.clone(), row);
        }
        if a.archived {
            continue;
        }
        let key = serde_json::to_string(&configuration(&a.definition))?;
        groups.entry(key).or_default().push(row);
        if !write && a.slug.is_none() && db.agent_identity(owner, &a.definition).await.is_err() {
            issues.push(
                json!({"id":id,"revision":a.current_revision,"reason":"identity_handle_required"}),
            );
        }
    }
    let mut imports = vec![];
    for group in groups.values() {
        let saved: Vec<_> = group
            .iter()
            .copied()
            .filter(|(_, a)| a.slug.is_some())
            .collect();
        let defaults: Vec<_> = group
            .iter()
            .copied()
            .filter(|(_, a)| signed_default(state, &a.definition))
            .collect();
        let primary = match (saved.as_slice(), defaults.as_slice(), group.as_slice()) {
            ([head], _, _) | ([], [head], _) | ([], [], [head]) => *head,
            _ => {
                for (id, a) in group {
                    issues.push(
                        json!({"id":id,"revision":a.current_revision,"reason":"choose_default"}),
                    );
                }
                continue;
            }
        };
        let Ok((base, kind, _)) = db.agent_identity(owner, &primary.1.definition).await else {
            continue;
        };
        imports.push((kind != "subscription", &primary.0, base, primary, group));
    }
    imports.sort_by_key(|(api, id, ..)| (*api, *id));
    for (api, _, base, head, group) in imports {
        let slug = if let Some(s) = &head.1.slug {
            s.clone()
        } else if let Some(other) = occupied.get(&base) {
            let Ok((_, other_kind, _)) = db.agent_identity(owner, &other.1.definition).await else {
                continue;
            };
            let qualifier = if (other_kind != "subscription") != api {
                Some(if api { "api" } else { "sub" })
            } else if head.1.definition.account_id == other.1.definition.account_id
                && restricted(&head.1.definition, &other.1.definition)
            {
                Some("review")
            } else {
                None
            };
            let qualified = format!("{base}-{}", qualifier.unwrap_or_default());
            if qualifier.is_none() || occupied.contains_key(&qualified) {
                issues.push(json!({"id":head.0,"revision":head.1.current_revision,"reason":"slug_conflict"}));
                continue;
            }
            qualified
        } else {
            base
        };
        let mut aliases = vec![];
        for row in group.iter().copied().filter(|r| r.0 != head.0) {
            if generated.contains(&row.0)
                || catalog::preset(&row.1.definition)
                    .is_some_and(|p| row.1.name == p || p.ends_with(&format!("/{}", row.1.name)))
            {
                aliases.push(row);
            } else {
                issues.push(
                    json!({"id":row.0,"revision":row.1.current_revision,"reason":"choose_default"}),
                );
            }
        }
        if !write && !aliases.is_empty() {
            let superseded = aliases.iter().map(|(id,a)|json!({"id":id,"revision":a.current_revision,"name":a.name,"preset":catalog::preset(&a.definition)})).collect::<Vec<_>>();
            preview.push(json!({"id":head.0,"revision":head.1.current_revision,"slug":slug,"aliases":superseded}));
        }
        if write && (head.1.slug.is_none() || !aliases.is_empty()) {
            db.consolidate_agents(owner, &slug, head, &aliases).await?;
        }
        occupied.insert(slug, head);
    }
    Ok((issues, preview))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Rename {
    expected_revision: i64,
    slug: Option<String>,
}
pub(super) async fn rename(
    State(s): Server,
    Extension(a): Auth,
    Path(id): Path<String>,
    Json(change): Json<Rename>,
) -> Response {
    if let Some(r) = a.account_write_refusal() {
        return r;
    }
    response(
        async {
            let owner = &a.principal.user_id;
            let db = store(&s)?;
            let head = db.agent(owner, &id).await?.context("agent_not_found")?;
            ensure!(
                !head.archived && head.current_revision == change.expected_revision,
                "agent_conflict"
            );
            if let Some(slug) = change.slug {
                db.rename_agent_slug(owner, &id, change.expected_revision, &slug)
                    .await?;
                reconcile(&s.accounts, owner, true).await?;
                return read(&s, owner, Some(&id)).await;
            }
            let slug = db.proposed_slug(owner, Some(&id), &head.definition).await?;
            Ok(json!({"slug":slug,"previous":head.slug}))
        }
        .await,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::capability_exposure::test_support::OWNER_ID;
    async fn queue_before_migration(
        db: &Store,
        alias: &str,
        preset: &str,
    ) -> Result<crate::managed_calls::lifecycle::Record> {
        let route = json!({"id":"@triage","revision":7,"agent_id":alias,"agent_revision":1,"class":"routine","chosen":{"provider_rank":0,"route_rank":1,"priority":0}});
        let raw = json!({"schema":1,"request_id":"pinned-before-migration","purpose":"analysis","instruction":"check",
            "context":{"scope":"current-worktree"},"access":"read-only","conversation":{"mode":"fresh"},
            "labels":{(calls::LABEL):format!("{alias}/1"),(calls::ROUTE_LABEL):calls::route_label(&route)}});
        let request = crate::managed_calls::Request::parse(&serde_json::to_vec(&raw)?).unwrap();
        let record = serde_json::from_value(
            json!({"schema":1,"call_id":"call-before","request_id":request.request_id,
            "request_digest":request.digest(),"provider":"codex","purpose":request.purpose,"access":request.access,
            "labels":request.labels,"placement":{"service_id":"svc-1","parent_session_id":"parent","parent_revision":"r1","machine_id":"hawk","workspace_id":"project","cwd":"/workspace"},
            "child_session_id":"child-before","state":"queued","revision":1,"created_at_ms":1,"updated_at_ms":1,"preset":preset}),
        )?;
        db.admit_managed_call(&record, &request).await
    }

    #[tokio::test]
    async fn ordinary_capture_restart_after_alias_consolidation() -> Result<()> {
        let fixture = peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let (_, alias, _) = tests_support::legacy_variant(state).await?;
        let db = store(state)?;
        db.start_capture(
            |_| Ok(()),
            crate::server::agent_tools::previous_group,
            Some(OWNER_ID),
            false,
        )
        .await?;
        startup(state).await;
        assert!(db.agent(OWNER_ID, &alias).await?.unwrap().archived);
        let root = fixture._root.path();
        let restarted = Store::connect(
            &format!(
                "sqlite://{}?mode=rwc",
                root.join("capabilities.sqlite").display()
            ),
            root.join("artifacts"),
        )
        .await?;
        restarted
            .start_capture(
                |_| Ok(()),
                crate::server::agent_tools::previous_group,
                Some(OWNER_ID),
                false,
            )
            .await?;
        startup(state).await;
        assert_eq!(
            restarted.portolan_history().await?.len(),
            db.portolan_history().await?.len()
        );
        Ok(())
    }

    #[tokio::test]
    async fn alias_tuple_survives_repeated_generation_and_preserves_the_original_revision()
    -> Result<()> {
        let fixture = peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let (account, alias, preset) = tests_support::legacy_variant(state).await?;
        let db = store(state)?;
        let d = db.agent_revision(OWNER_ID, &alias, 1).await?.unwrap();
        let full = format!("codex/{}", preset.id);
        let key = json!(["codex", account, full]).to_string();
        let canonical = db
            .agents(OWNER_ID)
            .await?
            .into_iter()
            .find(|(id, _)| id != &alias)
            .unwrap();
        let slug = db
            .proposed_slug(OWNER_ID, Some(&canonical.0), &canonical.1.definition)
            .await?;
        assert!(
            db.proposed_slug(OWNER_ID, None, &canonical.1.definition)
                .await
                .is_err()
        );
        db.rename_agent_slug(OWNER_ID, &canonical.0, canonical.1.current_revision, &slug)
            .await?;
        let report = migration::report(state, OWNER_ID).await?;
        assert_eq!(report["preview"][0]["id"], canonical.0);
        assert_eq!(report["preview"][0]["aliases"][0]["id"], alias);
        assert_eq!(report["preview"][0]["aliases"][0]["revision"], 1);
        assert!(!db.agent(OWNER_ID, &alias).await?.unwrap().archived);
        fixture.add("parent", "codex", false).await;
        let queued = queue_before_migration(db, &alias, &preset.id).await?;
        defaults::generate(&state.accounts, OWNER_ID).await?;
        use crate::session_folders::defaults::DefaultKey;
        let mut folders = db.load_session_folders().await?;
        folders[0].defaults.remove(&DefaultKey::DefaultAgentId);
        folders[0]
            .defaults
            .insert(DefaultKey::Preset, Some(full.clone()));
        db.replace_session_folders(Some(OWNER_ID), &folders).await?;
        state.hub.restore_session_folders(folders);
        let head = db.agent(OWNER_ID, &canonical.0).await?.unwrap();
        let original = catalog::preset(&head.definition);
        db.revise_agent(
            OWNER_ID,
            &canonical.0,
            head.current_revision,
            &head.name,
            &d,
            false,
        )
        .await?;
        let count = db.agents(OWNER_ID).await?.len();
        for _ in 0..2 {
            startup(state).await;
            assert_eq!(db.agents(OWNER_ID).await?.len(), count);
            let unchanged = legacy(state, OWNER_ID, "codex", Some(&account), original)
                .await
                .unwrap();
            assert_eq!(unchanged.id, canonical.0);
            assert_eq!(unchanged.preset.as_deref(), original);
            let folders = db.load_session_folders().await?;
            assert_eq!(
                folders[0].defaults[&DefaultKey::DefaultAgentId].as_deref(),
                Some(alias.as_str())
            );
            let replay = db.managed_call("parent", "call-before").await?.unwrap();
            assert!(replay == queued);
            let original = calls::restore(state, &replay).await?.unwrap();
            assert_eq!(original.id, alias);
            assert_eq!(original.revision, 1);
            assert_eq!(original.account.as_str(), account);
            assert_eq!(original.route.unwrap()["revision"], 7);
            assert_eq!(original.preset.as_deref(), Some(preset.id.as_str()));
            let b = legacy(state, OWNER_ID, "codex", Some(&account), Some(&full))
                .await
                .map_err(anyhow::Error::msg)?;
            assert_ne!(b.id, alias);
            assert_eq!(b.preset.as_deref(), Some(full.as_str()));
            assert_eq!(b.alias.as_ref(), Some(&alias));
            assert_eq!(
                db.generated_agent_id(OWNER_ID, &key).await?,
                Some(alias.clone())
            );
            assert_eq!(
                db.agent_revision(OWNER_ID, &alias, 1).await?,
                Some(d.clone())
            );
            for selector in ["old-model", alias.as_str()] {
                let selected = resolve(state, OWNER_ID, selector, &Value::Null, false)
                    .await
                    .map_err(anyhow::Error::msg)?;
                let legacy_name = legacy(state, OWNER_ID, selector, None, None)
                    .await
                    .map_err(anyhow::Error::msg)?;
                assert_eq!(legacy_name.alias, b.alias);
                assert_eq!(legacy_name.preset, b.preset);
                assert_eq!(selected.id, b.id);
                assert_eq!(selected.preset, b.preset);
            }
            assert_eq!(
                read(state, OWNER_ID, None).await?["agents"]
                    .as_array()
                    .unwrap()
                    .len(),
                1
            );
        }
        Ok(())
    }
}
