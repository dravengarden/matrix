use super::*;

const S: &str = "s";
const DEFAULT: &str = "codex · /tmp";

fn view(title: &str, preferences: &serde_json::Value) -> Option<ActorView> {
    let settings = Settings {
        title: Some(title.to_owned()),
        preferences: Some(preferences.clone()),
    };
    Some(ActorView {
        settings,
        ..ActorView::default()
    })
}

fn told(heard: &mut mpsc::UnboundedReceiver<ActorReport>) -> Vec<Command> {
    std::iter::from_fn(|| heard.try_recv().ok())
        .map(|report| report.rule)
        .collect()
}

/// The main Store gets no title and no options of a session that an actor has.
#[test]
fn the_hub_shows_what_the_actor_stored_and_stores_nothing_itself() {
    let (sink, mut writes) = StoreSink::channel(64, Arc::new(PersistenceHealth::default()));
    let hub = Hub::with_store(Some(sink));
    let (id, provider, cwd) = (S.to_owned(), "codex".to_owned(), "/tmp".to_owned());
    hub.create_local_session(
        id,
        provider,
        cwd,
        DEFAULT.to_owned(),
        SessionOrigin::Web,
        false,
    );
    let mut heard = hub.listen_for_actors();
    let old = serde_json::json!({"model": "one"});
    hub.show_actor(S, None);
    hub.show_read_actor(S, view(DEFAULT, &old).unwrap());
    assert_eq!(hub.config_preferences(S), Some(old.clone()));
    while writes.try_recv().is_ok() {}

    let title = || hub.session_info(S).unwrap().meta.title;
    hub.auto_title(S, "first words".to_owned());
    hub.rename_session(S, "mine".to_owned());
    hub.update_session_cwd(S, "/other".to_owned()).unwrap();
    assert_eq!(title(), DEFAULT);
    let rename = |title: &str, only: Option<&str>| Command::Rename {
        title: title.to_owned(),
        only: only.map(str::to_owned),
    };
    let expected = [
        rename("first words", Some(DEFAULT)),
        rename("mine", None),
        rename("codex · /other", Some(DEFAULT)),
    ];
    assert_eq!(told(&mut heard), expected);

    // A choice that the actor does not have yet is not shown.
    let two = serde_json::json!("two");
    let choose = || hub.set_config_preference(S, "model".to_owned(), two.clone());
    assert!(choose().is_err());
    let new = serde_json::json!({"model": "two"});
    hub.show_actor(S, view("mine", &new));
    assert_eq!(title(), "mine");
    choose().unwrap();
    assert_eq!(hub.config_preferences(S), Some(new.clone()));

    // The worker does not have it. A view from before that is no news.
    hub.set_config_options(
        S,
        serde_json::json!([{"id": "model", "currentValue": "one",
            "options": [{"value": "one"}]}]),
    );
    let corrected = hub.config_preferences(S).unwrap();
    assert_ne!(corrected, new);
    let corrections = corrections(&new, &corrected);
    assert_eq!(told(&mut heard), [Command::Corrected { corrections }]);
    hub.show_actor(S, view("mine", &new));
    assert_eq!(hub.config_preferences(S), Some(corrected));

    let own = |write: &StoreWrite| {
        let cwd = matches!(write, StoreWrite::UpdateCwd { title: Some(_), .. });
        cwd || matches!(
            write,
            StoreWrite::UpdateTitle { .. } | StoreWrite::UpdateConfigPreferences { .. }
        )
    };
    let writes: Vec<_> = std::iter::from_fn(|| writes.try_recv().ok()).collect();
    assert!(!writes.is_empty() && !writes.iter().any(own));
}

/// Nothing may leave for the worker that an installed release replaces.
#[tokio::test]
async fn the_reload_to_an_installed_release_tells_the_actor() {
    let hub = Hub::new();
    let (id, provider, cwd) = (S.to_owned(), "codex".to_owned(), "/tmp".to_owned());
    let title = DEFAULT.to_owned();
    hub.create_local_session(id, provider, cwd, title, SessionOrigin::Web, false);
    hub.set_agent_session_id(S, "native-thread".to_owned());
    hub.set_status(S, Status::Running, None);
    hub.set_background_tasks(S, 0);
    let mut heard = hub.listen_for_actors();
    hub.show_actor(S, Some(ActorView::default()));
    told(&mut heard);
    let before = hub.session_info(S).unwrap().meta;
    let behavior = crate::provider::legacy_behavior("codex");
    hub.begin_provider_reload(&before, "new", "new-digest", &behavior, false, None)
        .unwrap();
    assert_eq!(hub.status(S), Some(Status::Starting));
    assert_eq!(told(&mut heard), [Command::Reloading]);
}
