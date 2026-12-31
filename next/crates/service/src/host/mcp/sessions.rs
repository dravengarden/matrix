//! Reads of the owner's other sessions, the old names sessions.*.
use super::{
    Family,
    answer::no,
    help::{SDK_HEADER, SESSION_TYPES, SESSION_VIEW, TEXT_TYPES, Topic, declared},
};
use serde_json::json;

pub(super) const FAMILY: Family = Family {
    operations: &[],
    receipts: None,
    open: |_| true,
    answer: |_, _| Box::pin(async { no("unsupported_action") }),
};

pub(super) const TOPIC: Topic = Topic {
    name: "sessions",
    open: |_| !FAMILY.operations.is_empty(),
    value: |door| json!({"types":declared(door, "sessions", SDK)}),
    actions: |_| String::new(),
    cards: &[("sessions.event", |_| {
        "// await matrix.sessions.event(id, seq, {path?, describe?, offset?, chars?, limit?, expected?})\n\
        // Inspect raw JSON of a visible session: event(id, seq) without path describes the root shape.\n\
        // Then pass a string JSON pointer in path (e.g. '/update/content/text') with offset/chars (default 1000, max 4000).\n\
        // Objects/arrays page with offset/limit; use describe:true for shape. Continue from page.range.next; expected:revision detects changes.\n".into()
    })],
};

pub(super) const SDK: &[&str] = &[SDK_HEADER, TEXT_TYPES, SESSION_VIEW, SESSION_TYPES, METHODS];

const METHODS: &str = r#"
export interface Cowboy {
  sessions: { // same owner; id order; default50/max200; live pages; after=next
    list(q?:{after?:string;status?:string;limit?:number;query?:string;provider?:string;machine?:string;workspace?:string}):Promise<{sessions:SessionView[];next:string|null}>;
    info(id: string):Promise<SessionView>;
    usage(id: string):Promise<SessionUsageView>;
    queue(id: string, q?: MessageQuery):Promise<Message[]>;
    drafts(id: string, q?: MessageQuery):Promise<Message[]>;
    message(id: string, message_id: string, q?: TextWindow):Promise<Message>;
    events(id: string, q?: EventQuery):Promise<EventPage>;
    history(id: string, q?: Omit<EventQuery,"after">):Promise<HistoryPage>;
    event(id:string, seq:Seq, q?:EventDetailQuery):Promise<EventDetail>;
    search(id:string, q:SearchQuery):Promise<SearchPage>;
  };
}
"#;
