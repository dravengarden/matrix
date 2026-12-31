//! Reads of the agent's own session, the old names session.*.
//! The session is the one of the binding, never one that a program names.
use super::{
    Family, Mode,
    answer::no,
    help::{SDK_HEADER, SESSION_TYPES, SESSION_VIEW, TEXT_TYPES, Topic, declared},
    sessions,
};
use serde_json::json;

pub(super) const FAMILY: Family = Family {
    operations: &[
        "session.info",
        "session.usage",
        "session.queue",
        "session.drafts",
        "session.message",
        "session.events",
        "session.history",
        "session.event",
        "session.search",
    ],
    receipts: None,
    open: |door| door.policy.mode != Mode::List,
    answer: |door, ask| {
        Box::pin(async move {
            tokio::task::spawn_blocking(move || sessions::own(door, ask))
                .await
                .unwrap_or_else(|_| no("unavailable"))
        })
    },
};

pub(super) const TOPIC: Topic = Topic {
    name: "session",
    open: FAMILY.open,
    value: |door| json!({"types":declared(door, "session", SDK)}),
    actions: |_| String::new(),
    cards: &[("session.event", |_| {
        "// await matrix.session.event(seq, {path?, describe?, offset?, chars?, limit?, expected?})\n\
        // Inspect raw JSON: event(seq) without path describes the root shape.\n\
        // Then pass a string JSON pointer in path (e.g. '/update/content/text') with offset/chars (default 1000, max 4000).\n\
        // Objects/arrays page with offset/limit; use describe:true for shape. Continue from page.range.next; expected:revision detects changes.\n".into()
    })],
};

pub(super) const SDK: &[&str] = &[SDK_HEADER, TEXT_TYPES, SESSION_VIEW, SESSION_TYPES, METHODS];

const METHODS: &str = r#"
export interface Cowboy {
  session: {
    info():Promise<SessionView>;
    usage():Promise<SessionUsageView>;
    queue(q?: MessageQuery):Promise<Message[]>;
    drafts(q?: MessageQuery):Promise<Message[]>;
    message(id: string, q?: TextWindow):Promise<Message>; // full queued/draft text in pages
    events(q?: EventQuery):Promise<EventPage>;
    history(q?: Omit<EventQuery,"after">):Promise<HistoryPage>; // saved, backward, may lag; no wake
    event(seq:Seq, q?:EventDetailQuery):Promise<EventDetail>;
    search(q:SearchQuery):Promise<SearchPage>;
  };
}
"#;

#[cfg(test)]
mod tests;
