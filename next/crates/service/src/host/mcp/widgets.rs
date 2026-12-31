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
use crate::join::widgets;
use serde_json::{Value, json};
pub(super) const FAMILY: Family = Family {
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
            tokio::task::spawn_blocking(move || answer(d, a))
                .await
                .ok()
                .and_then(Result::ok)
                .unwrap_or_else(|| no("unavailable"))
        })
    },
};
pub(super) const TOPIC: Topic = Topic {
    name: "widgets",
    open: FAMILY.open,
    value: |_| json!({"types":([SDK,WIDGETS_TRANSPORT,WIDGETS_TYPES,WIDGET_NODE_FIELDS].concat())}),
    actions: |_| WIDGETS_TRANSPORT.into(),
    cards: &[],
};
pub(super) const RENDER: Topic = Topic {
    name: "widgets.json_render",
    open: FAMILY.open,
    value: |_| json!({"types":([SDK,WIDGETS_TRANSPORT,WIDGETS_JSON_RENDER,WIDGET_NODE_FIELDS].concat())}),
    actions: |_| String::new(),
    cards: &[],
};
fn answer(d: Door, a: Ask) -> anyhow::Result<Value> {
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
        return d.root.write_widget(s, op, &a.action, args, allowed);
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
// Img: {kind:"event";seq;index?} = the index-th image
// (default 0) of this session's event seq (for a tool call span from session.events(), either its starting `seq`
// or completion `to` works) | {kind:"artifact";url:"/api/artifacts/<sha256>.<ext>"} | {kind:"data";mime:"image/png";
// base64} (≤ 8 KiB, ≤ 256×256, only for bytes you wrote yourself). Never retype base64 from a file or tool output:
// use event. Never a remote URL. An event is stored as an artifact on write.
type Img = {kind:"event";seq:number;index?:number}|{kind:"artifact";url:string}|{kind:"data";mime:"image/png";base64:string};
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
