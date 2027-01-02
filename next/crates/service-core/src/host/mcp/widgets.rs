use super::{
    Ask, Door, Family, Mode,
    answer::{no, ok},
    calls::{
        input::valid_id,
        window::{arg_str, only_keys, page_limit},
    },
    help::Topic,
    reads,
};
use crate::{
    generated::FilePart,
    join::{
        manage::Place,
        widgets::{self, Files, Image, Wanted},
    },
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use machine_wire::CheckoutView;
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};
pub const FAMILY: Family = Family {
    operations: &[
        "widgets.publish",
        "widgets.update",
        "widgets.list",
        "widgets.read",
    ],
    receipts: Some("widgets"),
    open: |d| d.policy.mode != Mode::List && d.root.publishes_widgets(),
    answer: |d, a| {
        Box::pin(async move {
            let (d, a) = (Arc::new(d), Arc::new(a));
            let run = |files: Files| {
                let (d, a) = (d.clone(), a.clone());
                async move { tokio::task::spawn_blocking(move || answer(&d, &a, &files)).await }
            };
            let mut done = run(Files::default()).await;
            // Nothing is stored yet. The files are read without the ledger.
            if let Ok(Err(e)) = &done
                && let Some(wanted) = e.downcast_ref::<Wanted>()
            {
                done = run(images(&d, wanted).await).await;
            }
            done.ok()
                .and_then(Result::ok)
                .unwrap_or_else(|| no("unavailable"))
        })
    },
};
pub const TOPIC: Topic = Topic {
    name: "widgets",
    open: FAMILY.open,
    value: |_| json!({"types":([SDK,WIDGETS_TRANSPORT,WIDGETS_TYPES,WIDGET_NODE_FIELDS].concat())}),
    actions: |_| WIDGETS_TRANSPORT.into(),
    cards: &[],
};
pub const RENDER: Topic = Topic {
    name: "widgets.json_render",
    open: FAMILY.open,
    value: |_| json!({"types":([SDK,WIDGETS_TRANSPORT,WIDGETS_JSON_RENDER,WIDGET_NODE_FIELDS].concat())}),
    actions: |_| String::new(),
    cards: &[],
};
/// The path inside the worktree: a relative one stays, an absolute one must
/// lie inside `root`.
fn inside<'a>(path: &'a str, root: &str) -> Option<&'a str> {
    if !path.starts_with('/') {
        return Some(path);
    }
    path.strip_prefix(root.trim_end_matches('/'))?
        .strip_prefix('/')
        .filter(|rest| !rest.is_empty())
}

/// The worker waits 8 seconds for the whole answer. What is not there by
/// then counts as unreadable.
async fn images(d: &Door, wanted: &Wanted) -> Files {
    const ALL: usize = 32 * 1024 * 1024;
    let end = tokio::time::Instant::now() + std::time::Duration::from_secs(6);
    let (mut images, mut total) = (BTreeMap::new(), 0);
    for path in &wanted.paths {
        let image = match inside(path, &wanted.place.root) {
            None => Err(OUTSIDE),
            Some(_) if total > ALL => Err(TOGETHER),
            Some(path) => tokio::time::timeout_at(end, picture(d, &wanted.place, path))
                .await
                .unwrap_or(Err("the Machine took too long to send this image; retry")),
        };
        total += image.as_ref().map_or(0, Image::size);
        images.insert(path.clone(), image);
    }
    Files {
        place: Some(wanted.place.clone()),
        images,
    }
}

const OUTSIDE: &str =
    "outside the session worktree; save the image inside the worktree and name that path";
const TOGETHER: &str = "the widget's images decode to more than 32 MiB together";
const UNREADABLE: &str = "cannot read this image: it must be an existing .png, .jpg, .gif or .webp file of at most 4 MiB inside the session worktree";

/// The Machine sends an image in parts of base64, each for whole bytes.
async fn picture(d: &Door, place: &Place, path: &str) -> Result<Image, &'static str> {
    let peers = d.peers.upgrade().ok_or(UNREADABLE)?;
    let (mut bytes, mut known) = (Vec::new(), None::<(String, String)>);
    for _ in 0..32 {
        let view = CheckoutView::File {
            path: path.into(),
            root: place.root.clone(),
            offset: bytes.len() as u64,
            revision: known.as_ref().map(|(revision, _)| revision.clone()),
        };
        let raw = peers
            .clone()
            .view(
                place.machine.clone(),
                d.binding.launch.session_id.clone(),
                view,
            )
            .await
            .map_err(|_| UNREADABLE)?;
        let part: FilePart = serde_json::from_value(raw).map_err(|_| UNREADABLE)?;
        let media = part
            .media
            .ok_or("not a PNG, JPEG, GIF or WebP image by content")?;
        let now = (part.revision, media);
        if known.as_ref().is_some_and(|known| *known != now) {
            return Err("this image changed while it was read; retry");
        }
        let more = STANDARD.decode(&*part.text).map_err(|_| UNREADABLE)?;
        bytes.extend(more);
        let Some(next) = part.next else {
            return Image::of(&now.1, bytes).ok_or(UNREADABLE);
        };
        if next != bytes.len() as u64 {
            return Err(UNREADABLE);
        }
        known = Some(now);
    }
    Err(UNREADABLE)
}

fn answer(d: &Door, a: &Ask, files: &Files) -> anyhow::Result<Value> {
    let s = &d.binding.launch.session_id;
    let allowed = |tx: &rusqlite::Transaction<'_>| -> anyhow::Result<bool> {
        Ok(reads::caller(tx, &d.binding)?.as_ref() == Some(&d.sources.owner))
    };
    let args = &a.arguments;
    if matches!(a.action.as_str(), "widgets.publish" | "widgets.update") {
        let Some(op) = a.operation.as_deref().filter(|id| valid_id(id)) else {
            return Ok(no("invalid_operation"));
        };
        if op.starts_with("sa-") {
            return Ok(no("reserved_operation_prefix"));
        }
        return d.root.write_widget(s, op, &a.action, args, files, allowed);
    }
    if a.operation.is_some() {
        return Ok(no("invalid_operation"));
    }
    let db = d.root.journal();
    anyhow::ensure!(!db.needs_review(), "review");
    db.read_with(|tx| {
        if !allowed(tx)? {
            return Ok(no("permission_denied"));
        }
        if a.action == "receipts.get" {
            let Some(op) = args["operation"]
                .as_str()
                .filter(|id| valid_id(id) && args.as_object().is_some_and(|a| a.len() == 2))
            else {
                return Ok(no("invalid_operation"));
            };
            return Ok(ok(match widgets::receipt(tx, s, op)? {
                Some((_, v)) => json!({"status":"finished","result":v}),
                None => json!({"status":"unknown"}),
            }));
        }
        let result = (|| -> Result<Value, String> {
            if a.action == "widgets.list" {
                only_keys(args, &["after", "limit", "include_closed"])?;
                let limit = page_limit(args, 50, 200)?;
                let closed = match args.get("include_closed") {
                    None => false,
                    Some(v) => v.as_bool().ok_or("invalid_argument")?,
                };
                let after = if args.get("after").is_some() {
                    arg_str(args, "after")?
                } else {
                    ""
                };
                return widgets::list(tx, s, after, closed, limit)
                    .map_err(|_| "unavailable".into());
            }
            only_keys(args, &["widget_id", "offset", "chars"])?;
            let mut value = widgets::load(tx, s, arg_str(args, "widget_id")?)
                .map_err(|_| "unavailable")?
                .ok_or("unknown_widget")?
                .read();
            reads::documents::text_window(&mut value, "document", args)?;
            Ok(value)
        })();
        Ok(match result {
            Ok(v) => ok(v),
            Err(code) => no(&code),
        })
    })
}
const SDK: &str = r#"export interface Cowboy{widgets: {list(q?:any):Promise<unknown>;read(id:string,q?:TextWindow):Promise<unknown>}}//help("widgets")
"#;
const WIDGETS_TRANSPORT: &str = r##"
// A widget is a JSON document drawn as one row of this transcript; a later write
// replaces the row in place. Prose stays Markdown: publish only a table/status you will update,
// an image, or a decision with fixed options. A person's tap arrives as their next user message,
// composed by Matrix: `Widget #w3 “<title>” (revision 2): <button label>` or
// `Widget #w3 “<title>” (revision 2), <choice label>: <option labels joined "; ">`. Inputs sharing a
// `group` (or a lone input) take one decision, then stay inert until you change that input's labels.
// matrix_execute({action:"widgets.publish",operation,arguments:{widget_id?:Id,document:WidgetDocument}})
//   -> {status:"committed",widget_id,handle,revision:1,state_version} | error exists|widget_limit|invalid_widget{path,message}
// matrix_execute({action:"widgets.update",operation,arguments:{widget_id,expected_revision,change}})
//   change: {type:"replace",document} | {type:"patch",ops:PatchOp[]} | {type:"close",summary?}
//   -> committed{revision,state_version,closed} | error revision_conflict{current}|unknown_widget|closed|invalid_widget
// PatchOp: {op:"set"|"append",path,value} | {op:"remove",path}; path = JSON Pointer "/summary" or "#<node id>/steps/1/state".
// All ops apply or none; a missing path is invalid. Receipts: matrix_receipt({domain:"widgets",operation}).
// widgets.list({after?,limit?,include_closed?}) -> {widgets:{widget_id,handle,title,summary,revision,state_version,closed,updated_at_ms}[],next}
// widgets.read(id,{offset,chars}) -> that meta + interactions (newest 20) + document (JSON text window) + range.
"##;
const WIDGETS_TYPES: &str = r##"
type WidgetDocument = {schema:"cowboy.widget/1";title:string;summary?:string;root:Node;
  presentation?:{inline?:boolean;height?:"xs"|"sm"|"md"|"lg"}};
"##;
const WIDGET_NODE_FIELDS: &str = r##"
type Id = string; // [A-Za-z0-9_-]{1,64}
type Tone = "neutral"|"info"|"success"|"warning"|"error"|"running";
type Ref = {kind:"url";url:string /* https: only */}|{kind:"file";path:string;line?:number}|{kind:"pinned_doc";doc_id:string};
type Cell = string|number|boolean|null|{v:string|number|boolean|null;tone?:Tone;to?:Ref};
// Img: {kind:"file";path} = a .png/.jpg/.gif/.webp file (≤ 4 MiB) in your worktree, relative or absolute inside
// it; Matrix reads it on write (save images there first) | {kind:"event";seq;index?} = the index-th image
// (default 0) of this session's event seq (for a tool call span from session.events(), either its starting `seq`
// or completion `to` works) | {kind:"artifact";url:"/api/artifacts/<sha256>.<ext>"} | {kind:"data";mime:"image/png";
// base64} (≤ 8 KiB, ≤ 256×256, only for bytes you wrote yourself). Never retype base64 from a file or tool output:
// use file. Never a remote URL. file and event are stored as artifacts on write.
type Img = {kind:"file";path:string}|{kind:"event";seq:number;index?:number}|{kind:"artifact";url:string}|{kind:"data";mime:"image/png";base64:string};
type Node = {id?:Id;fallback?:string} & (
  | {type:"stack";direction?:"column"|"row";gap?:"xs"|"sm"|"md"|"lg";children:Node[]}
  | {type:"card";title?:string;subtitle?:string;status?:{label:string;tone?:Tone};children:Node[];actions?:Node[]}
  | {type:"section";title:string;collapsed?:boolean;children:Node[]} | {type:"divider"}
  | {type:"text";text:string /* inline Markdown */;variant?:"title"|"subtitle"|"body"|"caption";tone?:Tone}
  | {type:"kv";items:{k:string;v:string|number|boolean|null;tone?:Tone}[]}
  | {type:"list";items:{text:string;tone?:Tone;children?:unknown[]}[];ordered?:boolean}
  | {type:"table";columns:(string|{label:string;align?:"start"|"center"|"end";width?:"auto"|"min"|"max";
      format?:"text"|"number"|"percent"|"bytes"|"duration"|"date"|"code"|"status"})[];rows:Cell[][];caption?:string;
      sort?:boolean /* header sort */} /* the row shows 20 rows and 50 list/kv items; Open shows all */
  | {type:"link";label:string;to:Ref} | {type:"file";path:string;line?:number;summary?:string}
  | {type:"status";label:string;tone:Tone} | {type:"progress";value?:number /* 0..1 */;label?:string;tone?:Tone}
  | {type:"steps";steps:{label:string;state:"pending"|"active"|"done"|"failed"|"skipped";detail?:string}[]}
  | {type:"alert";severity:"info"|"success"|"warning"|"error";title?:string;text:string}
  | {type:"image";alt:string;src:Img;caption?:string;fit?:"contain"|"cover";height?:"xs"|"sm"|"md"|"lg"}
  | {type:"gallery";images:{src:Img;alt:string;caption?:string}[]} /* the row shows 6; Open shows all */
  | {type:"button";id:Id;label:string;action:{kind:"prompt"}|{kind:"copy";text:string}|{kind:"open";to:Ref};
      variant?:"primary"|"secondary"|"text"|"destructive";confirm?:string;group?:string}
  | {type:"choice";id:Id;label:string;options:{value:Id;label:string;detail?:string}[];multiple?:boolean;
      max_selected?:number;value?:Id|Id[];submit?:{label?:string};group?:string});
// Bounds: 24 KiB, 400 nodes, depth 12, table 200x12, 2000 cells/document; percent cells are 0..1.
// Unknown node types are refused. Images open the lightbox.
"##;
const WIDGETS_JSON_RENDER: &str = r##"
// Flat json-render input for widgets.publish and widgets.update change.type=replace.
// Use the shared Node field descriptions below for props. The type and children
// references go outside props, and the element key supplies id.
type WidgetDocument = {schema:"cowboy.widget/json-render/1";title:string;summary?:string;root:Id;
  elements:Record<Id,{type:Node["type"];props:object;children?:Id[]}>;
  presentation?:{inline?:boolean;height?:"xs"|"sm"|"md"|"lg"}};
// This profile supports all declarative widget types. For a card with buttons, place
// buttons in children. Use an actual tree: no cycles, reused or unused elements.
// Each element may contain type, props and children. State, on, repeat and other
// runtime fields are unsupported. Both input and canonical output are capped at 24 KiB.
// Example:
// {"schema":"cowboy.widget/json-render/1","title":"Build","root":"report","elements":{
//   "report":{"type":"stack","props":{},"children":["stage"]},
//   "stage":{"type":"progress","props":{"label":"Tests","value":0.5}}
// }}
// Read and patch continue to use the canonical nested tree and node ids.
"##;
