//! A thread of the Controller has a fixed stack, and a future is built on it
//! before it moves to the heap. So those of the library must be small.
use super::{
    super::transfers::{Restored, ask, end, give, hold_open, settle, take},
    *,
};
use crate::{
    model::QueuedMessage,
    server::draft_documents,
    store::library::{
        purge::Folders,
        removal::{Request, Step},
    },
};

const LIMIT: usize = 100 * 1024;

fn handler3<A, B, C, F>(_: impl Fn(A, B, C) -> F) -> usize {
    size_of::<F>()
}

fn handler4<A, B, C, D, F>(_: impl Fn(A, B, C, D) -> F) -> usize {
    size_of::<F>()
}

fn handler5<A, B, C, D, E, F>(_: impl Fn(A, B, C, D, E) -> F) -> usize {
    size_of::<F>()
}

#[tokio::test(flavor = "multi_thread")]
async fn no_future_of_the_library_needs_much_of_a_stack() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path()).await;
    let (hub, store, home) = (&server.hub, &server.store, &server.home.service);
    let ledger = home.ledger().await.unwrap();
    let floor = dir.path();
    let commands = commands(home);
    let purge = Command::Removal(Step::Record {
        operation: "o".into(),
        request: Request::Purge(Folders {
            user: None,
            sees_all: true,
            folders: Vec::new(),
            occupied: Vec::new(),
        }),
    });
    let message = || -> QueuedMessage { unreachable!("only its size is asked for") };
    let size_of_take = |draft: fn() -> Restored| {
        // Never called: a closure is enough to name the future.
        handler3(move |hub: Hub, store: Store, (): ()| async move {
            take(&hub, &store, "s", "t", draft()).await
        })
    };
    let sizes = [
        (
            "command",
            size_of_val(&home.command("a", "b", "c", Value::Null)),
        ),
        ("library command", size_of_val(&commands.command(purge))),
        (
            "start",
            size_of_val(&super::super::start(Some(store), home, hub)),
        ),
        ("import", size_of_val(&store.import_library(&ledger, floor))),
        ("read of the main Store", size_of_val(&store.main_library())),
        ("read of the drafts", size_of_val(&store.main_drafts())),
        ("read of the folders", size_of_val(&store.main_folders())),
        ("reserved sessions", size_of_val(&store.reserved_sessions())),
        ("ask", size_of_val(&ask(store, "s", "t"))),
        ("end", size_of_val(&end(hub, store, "s", "t"))),
        ("hold at a start", size_of_val(&hold_open(store, hub))),
        ("settle", size_of_val(&settle(hub, store, home))),
        (
            "take",
            size_of_take(|| unreachable!("only its size is asked for")),
        ),
        (
            "give",
            handler3(|hub: Hub, store: Store, (): ()| async move {
                give(&hub, &store, "s", "t", message()).await
            }),
        ),
        (
            "today: trash only a folder",
            handler4(draft_documents::trash_folder_only),
        ),
        (
            "today: undo",
            handler5(draft_documents::undo_trash_folder_only),
        ),
        (
            "today: purge plan",
            handler4(draft_documents::purge_trash_plan),
        ),
        ("today: purge drafts", handler4(draft_documents::purge)),
        (
            "today: restore to a session",
            handler5(draft_documents::restore_to_session),
        ),
        (
            "today: archive a session draft",
            handler5(draft_documents::trash_session_draft),
        ),
        (
            "test: start of a server",
            size_of_val(&Server::start(floor)),
        ),
    ];
    for (name, size) in sizes {
        println!("future {size:>8} {name}");
    }
    let large: Vec<_> = sizes.iter().filter(|(_, size)| *size > LIMIT).collect();
    assert!(large.is_empty(), "{large:?}");
    drop((ledger, commands));
    server.stop().await;
}
