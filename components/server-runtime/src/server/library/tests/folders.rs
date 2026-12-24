use super::*;
use crate::{
    actor_ledger::WriteClass,
    session_folders::SessionFolders,
    store::library::{
        folders::{Change, Contents, Refused},
        removal::{Answer, Request as Removing, Step},
    },
};

/// The rows without the times of the writes.
pub(super) fn timeless(mut contents: Contents) -> Contents {
    for folder in &mut contents.folders {
        (folder.created_at_ms, folder.updated_at_ms) = (0, 0);
    }
    contents
}

pub(super) async fn ledger_folders(home: &OpenedHomeAdmission) -> Contents {
    let ledger = home.service.ledger().await.unwrap();
    ledger.read(rows_of).unwrap()
}

fn rows_of(db: &Connection) -> Result<Contents> {
    crate::store::library::folders::read(db)
}

/// Copy what the main Store has, like the later move.
pub(super) async fn import(store: &Store, home: &OpenedHomeAdmission) -> (Contents, Vec<String>) {
    let contents = store.main_folders().await.unwrap();
    let ledger = home.service.ledger().await.unwrap();
    let install = ledger.clone();
    tokio::task::spawn_blocking(move || install.install_core::<LibraryTables>())
        .await
        .unwrap()
        .unwrap();
    let rows = contents.clone();
    let orphans = ledger
        .core::<LibraryTables, _>(WriteClass::Control, move |tx| rows.import(tx, 1))
        .await
        .unwrap();
    (contents, orphans)
}

/// None if this operation is already stored.
pub(super) async fn command(
    home: &OpenedHomeAdmission,
    id: &str,
    command: Command,
) -> Result<Option<Value>> {
    // A folder is removed in two steps, here without pinned documents.
    if let Command::Folders(change) = &command
        && change.mutation == "remove"
    {
        let request = Removing::Remove(change.clone());
        let removed = Box::pin(remove(home, id, request)).await?;
        return Ok(removed.map(|_| json!("stored")));
    }
    let command = serde_json::to_value(command).unwrap();
    let turn = home.service.command(LIBRARY, LIBRARY, id, command).await?;
    Ok(turn.reply)
}

/// The removed folders, or None if the ledger knows `id` already.
pub(super) async fn remove(
    home: &OpenedHomeAdmission,
    id: &str,
    request: Removing,
) -> Result<Option<Vec<String>>> {
    let operation = id.to_owned();
    let record = Command::Removal(Step::Record { operation, request });
    let Some(recorded) = command(home, id, record).await? else {
        return Ok(None);
    };
    let Reply::Removal(answer) = serde_json::from_value(recorded)? else {
        panic!("another answer");
    };
    let answer = if let Answer::Clear { .. } = answer {
        let operation = id.to_owned();
        let end = Command::Removal(Step::End { operation });
        let ended = command(home, &format!("{id}/end"), end).await?;
        let Reply::Removal(answer) = serde_json::from_value(ended.unwrap())? else {
            panic!("another answer");
        };
        answer
    } else {
        answer
    };
    match answer {
        Answer::Removed(folders) => Ok(Some(folders)),
        other => panic!("{other:?}"),
    }
}

/// The Hub of today: it decides in memory and then stores the effects.
pub(super) struct Today {
    pub(super) tree: SessionFolders,
    pub(super) store: Store,
}

impl Today {
    pub(super) async fn tree_of(store: &Store) -> SessionFolders {
        store.main_folders().await.unwrap().tree().unwrap()
    }

    pub(super) async fn change(&mut self, change: &Change) -> Result<(), String> {
        let actor = FolderActor {
            user_id: change.user.clone(),
            sees_all: change.sees_all,
        };
        let mut tree = self.tree.clone();
        let effects = tree.apply(&actor, &change.mutation, &change.args)?;
        self.tree = tree;
        if let Some(owner) = effects.replaced_owner {
            let folders = self.tree.folders_of(owner.as_deref());
            let stored = self
                .store
                .replace_session_folders(owner.as_deref(), &folders);
            stored.await.unwrap();
        }
        let places = effects.placements;
        self.store.update_session_placement(&places).await.unwrap();
        Ok(())
    }
}

/// Two owners, one shared folder, one in the Trash, and defaults that a later
/// release wrote.
pub(super) async fn seed(store: &Store) {
    store
        .execute_for_test(
            "INSERT INTO machines(id,display_name,connection_mode,platform,architecture)
             VALUES ('local','Local','outbound_wss','linux','x86_64')",
        )
        .await
        .unwrap();
    for n in 0..8 {
        store
            .execute_for_test(&format!(
                "INSERT INTO sessions(id,provider,machine_id,title,status,origin,cwd,created_at_ms,updated_at_ms,folder_id)
                 VALUES ('s{n}','claude-code','local','S','idle','web','/tmp',{n},{n},{})",
                ["NULL", "''", "'a0'", "'trashed'"][n % 4]
            ))
            .await
            .unwrap();
    }
    for (id, owner, parent, trashed, defaults) in [
        (
            "a0",
            "'alice'",
            "NULL",
            "NULL",
            r#"{"later_field":{"x":[1]},"machine":"hawk"}"#,
        ),
        (
            "a1",
            "'alice'",
            "'a0'",
            "NULL",
            r#"{"default_agent_id":"g","_agent_epoch":"g"}"#,
        ),
        ("trashed", "'alice'", "NULL", "7", "{}"),
        ("b0", "'bob'", "NULL", "NULL", "{}"),
        ("shared", "NULL", "NULL", "NULL", "{}"),
    ] {
        store
            .execute_for_test(&format!(
                "INSERT INTO session_folders(id,owner_user_id,name,parent_id,position,created_at_ms,
                     updated_at_ms,defaults_json,trashed_at_ms)
                 VALUES ('{id}',{owner},'{id}',{parent},0,1,1,'{defaults}',{trashed})"
            ))
            .await
            .unwrap();
    }
}

pub(super) fn random_change(random: &mut StdRng, tree: &SessionFolders, n: usize) -> Change {
    let mut ids: Vec<String> = tree.folders().iter().map(|f| f.id.clone()).collect();
    ids.push("unknown".into());
    ids.sort();
    let mut pick = || ids[random.gen_range(0..ids.len())].clone();
    let (id, other, third) = (pick(), pick(), pick());
    let parent = if random.gen_bool(0.4) {
        Value::Null
    } else {
        json!(other)
    };
    let project = ["p", "q", ""][random.gen_range(0..3)];
    let name = ["New", " "][n % 2];
    let (mutation, args) = match random.gen_range(0..13) {
        0..=2 => (
            "create",
            json!({"id": format!("f{n}"), "name": format!("F {n}"), "parent": parent}),
        ),
        3 => ("rename", json!({"id": id, "name": name})),
        4 | 5 => ("move", json!({"id": id, "parent": parent})),
        6 => (
            "reorder",
            json!({"parent": parent, "order": [third, id, other]}),
        ),
        7 => ("bind", json!({"id": id, "project": project})),
        8..=10 => {
            let sessions = [format!("s{}", n % 8), format!("s{}", n % 3)];
            ("place", json!({"folder": parent, "session_ids": sessions}))
        }
        11 => ("remove", json!({"id": id})),
        _ => (
            "defaults",
            json!({"id": id, "values": {"machine": format!("m{n}")}, "inherit": ["runtime_machine"]}),
        ),
    };
    let user = [Some("alice"), Some("bob"), None][random.gen_range(0..3)];
    Change {
        user: user.map(str::to_owned),
        sees_all: user.is_none() || random.gen_bool(0.2),
        mutation: mutation.into(),
        args,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn folders_and_places_change_like_today_over_random_changes() {
    for seed_number in 0..4 {
        // Removing a folder also moves the folders of another owner in it, and
        // today only the rows of the first owner are written. So with mixed
        // owners the memory of today is the measure, not its rows.
        let mixed = seed_number % 2 == 1;
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let store = store(dir).await;
        seed(&store).await;
        let mut home = open(dir).await;
        let (imported, orphans) = import(&store, &home).await;
        assert!(orphans.is_empty());
        assert_eq!(imported, ledger_folders(&home).await);
        let mut today = Today {
            tree: imported.tree().unwrap(),
            store,
        };
        let mut random = StdRng::seed_from_u64(seed_number);
        let (mut stored, mut refused) = (0, 0);
        for n in 0..150 {
            let mut change = random_change(&mut random, &today.tree, n);
            if !mixed {
                (change.user, change.sees_all) = (Some("alice".into()), false);
            }
            let id = format!("alice/folders/{n}");
            let expected = today.change(&change).await;
            let answer = command(&home, &id, Command::Folders(change.clone())).await;
            match (&expected, &answer) {
                (Ok(()), Ok(reply)) => {
                    assert_eq!(*reply, Some(json!("stored")));
                    stored += 1;
                }
                (Err(reason), Err(error)) => {
                    let ours = error.downcast_ref::<Refused>();
                    let ours = ours.unwrap_or_else(|| panic!("{error:#}"));
                    assert_eq!(&ours.0, reason);
                    refused += 1;
                }
                _ => panic!("{change:?}: {expected:?} but {answer:?}"),
            }
            let ledger = ledger_folders(&home).await;
            let main = today.store.main_folders().await.unwrap();
            if !mixed {
                assert_eq!(timeless(ledger.clone()), timeless(main), "{change:?}");
            }
            // A new folder is last in the list until a restart sorts it by
            // position. The ledger always gives the sorted list.
            let mut sorted = today.tree.clone();
            sorted.set_folders(sorted.folders().to_vec());
            assert_eq!(ledger.tree().unwrap().value(), sorted.value());
            if n % 50 == 49 {
                // The same operation again, now after a restart.
                let before = ledger_folders(&home).await;
                let runtime = Arc::downgrade(&home.runtime().unwrap());
                home.shutdown().await.unwrap();
                drop(home);
                gone(&runtime).await;
                home = open(dir).await;
                if expected.is_ok() {
                    let repeated = command(&home, &id, Command::Folders(change)).await;
                    assert_eq!(repeated.unwrap(), None);
                }
                assert_eq!(ledger_folders(&home).await, before);
            }
        }
        assert!(stored > 40 && refused > 20, "{stored} and {refused}");
        let later: Value = serde_json::from_str(
            &ledger_folders(&home)
                .await
                .folders
                .iter()
                .find(|folder| folder.id == "a0")
                .map_or_else(
                    || r#"{"later_field":{"x":[1]}}"#.to_owned(),
                    |folder| folder.defaults_json.clone(),
                ),
        )
        .unwrap();
        assert_eq!(later["later_field"], json!({"x": [1]}));

        let sessions = vec!["s2".to_owned()];
        command(&home, "gone", Command::Forget { sessions })
            .await
            .unwrap();
        let places = ledger_folders(&home).await.places;
        assert!(places.iter().all(|(session, _)| session != "s2"));
        home.shutdown().await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn folders_are_imported_once_or_not_at_all() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let store = store(dir).await;
    seed(&store).await;
    let home = open(dir).await;
    let (imported, _) = import(&store, &home).await;
    assert_eq!(imported.folders.len(), 5);
    assert_eq!(imported.places.len(), 6);
    let ledger = home.service.ledger().await.unwrap();
    let again = ledger
        .core::<LibraryTables, _>(WriteClass::Control, move |tx| imported.import(tx, 2))
        .await;
    assert!(again.unwrap_err().to_string().contains("already has"));
    drop(ledger);
    home.shutdown().await.unwrap();
}

pub(super) fn as_admin(mutation: &str, args: Value) -> Change {
    Change {
        user: Some("alice".into()),
        sees_all: true,
        mutation: mutation.into(),
        args,
    }
}

/// A folder of Bob in one of Alice. Alice removes hers.
#[tokio::test(flavor = "multi_thread")]
async fn removing_a_folder_stores_the_folders_of_another_owner_in_it() {
    let nest = as_admin("move", json!({"id": "b0", "parent": "a1"}));
    let remove = as_admin("remove", json!({"id": "a1"}));
    let row = |contents: &Contents, id: &str| {
        let row = contents.folders.iter().find(|row| row.id == id);
        row.map(|row| (row.parent_id.clone(), row.position, row.folder_revision))
    };

    // Today the row of Bob keeps naming the folder that is gone.
    let old_dir = tempfile::tempdir().unwrap();
    let old = store(old_dir.path()).await;
    seed(&old).await;
    let mut today = Today {
        tree: old.main_folders().await.unwrap().tree().unwrap(),
        store: old,
    };
    today.change(&nest).await.unwrap();
    today.change(&remove).await.unwrap();
    let left = today.store.main_folders().await.unwrap();
    let orphan = row(&left, "b0").unwrap();
    assert_eq!(orphan.0.as_deref(), Some("a1"));

    // The import takes it to the top level and keeps every other value.
    let home = open(old_dir.path()).await;
    let (_, orphans) = import(&today.store, &home).await;
    assert_eq!(orphans, ["b0"]);
    let moved = ledger_folders(&home).await;
    assert_eq!(moved.folders.len(), left.folders.len());
    assert_eq!(row(&moved, "b0"), Some((None, orphan.1, orphan.2)));
    let mut expected = left;
    let place = expected.folders.iter().position(|row| row.id == "b0");
    expected.folders[place.unwrap()].parent_id = None;
    assert_eq!(moved, expected);
    home.shutdown().await.unwrap();
    let ledger = state(old_dir.path()).join("home.sqlite3");
    let query = "SELECT CAST(orphans AS TEXT) FROM core_library_folders_moved";
    assert_eq!(rows(&ledger, query), [["1"]]);

    // The ledger writes both owners in one commit, and no third one.
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let new = store(dir).await;
    seed(&new).await;
    let home = open(dir).await;
    import(&new, &home).await;
    command(&home, "nest", Command::Folders(nest))
        .await
        .unwrap();
    let before = ledger_folders(&home).await;
    command(&home, "remove", Command::Folders(remove))
        .await
        .unwrap();
    let after = ledger_folders(&home).await;
    // The same tree as in the memory of today, and now stored.
    let mut sorted = today.tree.clone();
    sorted.set_folders(sorted.folders().to_vec());
    assert_eq!(after.clone().tree().unwrap().value(), sorted.value());
    let (parent, _, revision) = row(&after, "b0").unwrap();
    assert_eq!(parent.as_deref(), Some("a0"));
    assert_eq!(revision, row(&before, "b0").unwrap().2 + 1);
    assert_eq!(row(&after, "a1"), None);
    assert_eq!(
        row(&after, "a0").unwrap().2,
        row(&before, "a0").unwrap().2 + 1
    );
    assert_eq!(row(&after, "shared"), row(&before, "shared"));

    let runtime = Arc::downgrade(&home.runtime().unwrap());
    home.shutdown().await.unwrap();
    drop(home);
    gone(&runtime).await;
    let home = open(dir).await;
    assert_eq!(ledger_folders(&home).await, after);
    home.shutdown().await.unwrap();
}
