use super::*;
family!(
    "preferences",
    ["preferences.schema", "preferences.get"],
    |d: &Door| d.sources.about || d.sources.code || d.root.settings_integration,
    r#"export interface Cowboy{preferences: {schema():Promise<unknown>;get(s:"code"|"about"|"skills"|"context_rollover"):Promise<unknown>}}//help("preferences")
"#
);
fn read(r: &Reader, op: &str, args: &Value) -> Read {
    let d = r.door;
    if op == "preferences.schema" {
        only_keys(args, &[])?;
        let mut scopes = json!({});
        if d.sources.about {
            scopes["about"] = json!({"storage":"database","ownership":"current_user",
        "fields":{"usage_order":{"type":"unique_id_array","default":[]},
                  "machine_order":{"type":"unique_id_array","default":[]},
                  "usage_windows":{"type":"unique_id_array","default":[],"meaning":"Per Identity, identity_id::meter::5h::W or identity_id::meter::W::5h. Use auto for default meter. W means weekly. Hide identity_id in usage_top_bar_hidden."},
                  "usage_top_bar_hidden":{"type":"unique_id_array","default":[],"meaning":"Usage choice IDs hidden from the Desktop top-bar usage strip; every other account is shown in usage_order"}},
        "unique_id_array":{"max_items":256,"max_bytes":128}});
            if (super::super::resources::layout::FAMILY.open)(d) {
                scopes["about"]["write"] = json!("preferences.update");
            }
        }
        if d.root.settings_integration {
            scopes["skills"] =
                json!({"storage":"database","ownership":"current_user","write":"person_only"});
        }
        if d.sources.code {
            scopes["code"] = json!({"meaning":"Review directory defaults: the code context Review opens for a session","storage":"database via existing folder/mobile-review sync","ownership":"calling session or its owner's folder","read":"cowboy.preferences.get('code')"});
        }
        if d.root.renews_contexts() {
            scopes["context_rollover"] = json!({"storage":"database","ownership":"current_user","write":"person_only",
                "meaning":"Whether a long rest renews the context of a session, from which size, and after how many idle minutes per provider. sessions.context_rollover is what holds for one session"});
        }
        if d.sources.code && (super::super::resources::layout::FAMILY.open)(d) {
            scopes["code"]["write"] = json!("preferences.update with folder_id");
        }
        return Ok(json!({"scopes":scopes}));
    }
    only_keys(args, &["scope"])?;
    match arg_str(args, "scope")? {
        "skills" if d.root.settings_integration => {
            let (revision, values) =
                crate::join::skills::read(r.tx, r.owner).map_err(|_| "preferences_unavailable")?;
            Ok(json!({"preferences":{"scope":"skills","revision":revision,"values":values}}))
        }
        "about" if d.sources.about => {
            let mut v =
                crate::host::storage::layout::observed(r.tx, r.owner).map_err(|_| "unavailable")?;
            let machines=r.machines.iter().map(|m|{let id=&m["id"];json!({"id":id,"name":d.sources.names["machines"].get(id.as_str().unwrap_or_default()).unwrap_or(id)})}).collect::<Vec<_>>();
            let accounts = d
                .sources
                .layout_accounts
                .iter()
                .map(|id| json!({"id":format!("bound-{id}"),"identity_id":format!("bound-{id}"),"name":r.label(id)}))
                .collect::<Vec<_>>();
            v["choices"] = json!({"machine_order":machines,"usage_order":accounts});
            Ok(v)
        }
        "code" if d.sources.code => code(r),
        "context_rollover" if d.root.renews_contexts() => {
            crate::join::renewal::settings::read(r.tx, r.owner).map_err(|_| "unavailable".into())
        }
        "skills" | "about" | "code" | "superagent" | "context_rollover" => {
            Err("capability_disabled".into())
        }
        _ => Err("unknown_scope".into()),
    }
}
fn code(r: &Reader) -> Read {
    let id = &r.door.binding.launch.session_id;
    let tree = r
        .door
        .root
        .observed_folders(r.tx)
        .map_err(|_| "unavailable")?;
    let placement = tree
        .places
        .iter()
        .find(|p| p.session == *id)
        .and_then(|p| p.folder.as_ref());
    let mut dirs = Vec::new();
    for f in tree.folders.into_iter().filter(|f| f.trashed_ms.is_none()) {
        let mut own = json!({});
        for setting in f.defaults.unwrap_or_default() {
            if matches!(
                setting.field,
                crate::generated::DefaultField::ReviewDirectory
            ) {
                if let Some(s) = setting
                    .value
                    .as_deref()
                    .and_then(|v| v.strip_prefix("session::"))
                    && (registration(r.tx, s)
                        .map_err(|_| "unavailable")?
                        .is_none_or(|v| v["owner"]["Person"] != r.owner)
                        || binding(r.tx, s)
                            .map_err(|_| "unavailable")?
                            .is_none_or(|v| v.binding.launch.system))
                {
                    continue;
                }
                own = json!({"directory":setting.value});
            }
        }
        dirs.push(
            json!({"id":f.id,"name":f.name,"parent":f.parent,"project":f.project,"override":own}),
        );
    }
    let projects = &r.door.sources.projects;
    let key: Option<(String, String)> =
        r.tx.query_row(
            "SELECT machine,root FROM service_projects WHERE session=?",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|_| "unavailable")?;
    let project = key
        .and_then(|(machine, path)| {
            projects
                .iter()
                .find(|p| p["machine"] == machine && p["path"] == path)
        })
        .map(|p| &p["project"]);
    Ok(
        json!({"scope":"code","session_id":id,"override":{},"placement":placement,"project":project,"directories":dirs,"projects":projects,
 "semantics":"Missing override inherits; null is Automatic; project follows the associated checkout; session::<id> follows that visible session worktree. Defaults never change Agent execution."}),
    )
}
