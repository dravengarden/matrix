//! Admit the flat json-render document into the canonical Cowboy widget tree.
use super::{DOCUMENT_BYTES, Invalid, JSON_DEPTH, NODE_DEPTH, NODES, SCHEMA};
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};

const INPUT_SCHEMA: &str = "cowboy.widget/json-render/1";

struct Tree<'a> {
    elements: &'a Map<String, Value>,
    visited: HashSet<String>,
    keys_by_path: HashMap<String, String>,
}

impl Tree<'_> {
    fn node(&mut self, key: &Value, path: &str, at: &str, depth: usize) -> Result<Value, Invalid> {
        let id = key
            .as_str()
            .filter(|id| super::valid_id(id))
            .ok_or_else(|| Invalid::at(at, "expected an element id"))?;
        if depth > NODE_DEPTH {
            return Err(Invalid::at(at, "nested more than 12 nodes deep"));
        }
        let source = format!("elements.{id}");
        let element = self
            .elements
            .get(id)
            .and_then(Value::as_object)
            .ok_or_else(|| Invalid::at(at, "expected a reference to an existing element"))?;
        if !self.visited.insert(id.to_owned()) {
            return Err(Invalid::at(
                at,
                "element has more than one reference or forms a cycle",
            ));
        }
        if element
            .keys()
            .any(|name| !matches!(name.as_str(), "type" | "props" | "children"))
        {
            return Err(Invalid::at(
                &source,
                "only type, props and children are supported",
            ));
        }
        let kind = element
            .get("type")
            .and_then(Value::as_str)
            .ok_or_else(|| Invalid::at(&format!("{source}.type"), "expected a type"))?;
        let mut node = element
            .get("props")
            .and_then(Value::as_object)
            .cloned()
            .ok_or_else(|| Invalid::at(&format!("{source}.props"), "expected an object"))?;
        if node
            .keys()
            .any(|name| matches!(name.as_str(), "id" | "type" | "children" | "actions"))
        {
            return Err(Invalid::at(&format!("{source}.props"), "reserved property"));
        }
        self.keys_by_path.insert(path.to_owned(), id.to_owned());
        node.insert("id".to_owned(), Value::from(id));
        node.insert("type".to_owned(), Value::from(kind));
        let container = matches!(kind, "stack" | "card" | "section");
        if let Some(children) = element.get("children") {
            let children = super::array(Some(children), &format!("{source}.children"), NODES)?;
            if !container && !children.is_empty() {
                return Err(Invalid::at(
                    &format!("{source}.children"),
                    "only containers can have children",
                ));
            }
            if container {
                let nested = children
                    .iter()
                    .enumerate()
                    .map(|(i, child)| {
                        self.node(
                            child,
                            &format!("{path}.children[{i}]"),
                            &format!("{source}.children[{i}]"),
                            depth + 1,
                        )
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                node.insert("children".to_owned(), Value::Array(nested));
            }
        } else if container {
            node.insert("children".to_owned(), Value::Array(Vec::new()));
        }
        Ok(Value::Object(node))
    }

    fn input_error(&self, mut error: Invalid) -> Invalid {
        let candidate = self
            .keys_by_path
            .iter()
            .filter_map(|(path, id)| {
                let suffix = error.path.strip_prefix(path)?;
                (suffix.is_empty() || suffix.starts_with('.')).then_some((path, id, suffix))
            })
            .max_by_key(|(path, _, _)| path.len());
        if let Some((_, id, suffix)) = candidate {
            let direct = matches!(suffix, "" | ".type" | ".id" | ".children");
            let props = if direct { "" } else { ".props" };
            error.path = format!("elements.{id}{props}{suffix}");
        }
        error
    }
}

/// Validate a nested Cowboy document or normalize and validate a json-render input.
///
/// # Errors
/// The first refused field, addressed in the submitted representation.
pub fn prepare_input(document: &Value) -> Result<Value, Invalid> {
    if document.get("schema").and_then(Value::as_str) != Some(INPUT_SCHEMA) {
        super::validate(document)?;
        return Ok(document.clone());
    }
    if serde_json::to_vec(document).map_or(usize::MAX, |bytes| bytes.len()) > DOCUMENT_BYTES {
        return Err(Invalid::at(
            "document",
            "json-render input larger than 24 KiB",
        ));
    }
    if super::json_depth(document) > JSON_DEPTH {
        return Err(Invalid::at("document", "nested more than 32 values deep"));
    }
    if document.as_object().is_some_and(|map| {
        map.keys().any(|key| {
            !matches!(
                key.as_str(),
                "schema" | "root" | "elements" | "title" | "summary" | "presentation" | "icon"
            )
        })
    }) {
        return Err(Invalid::at("document", "unexpected document field"));
    }
    let elements = document
        .get("elements")
        .and_then(Value::as_object)
        .filter(|elements| !elements.is_empty() && elements.len() <= NODES)
        .ok_or_else(|| Invalid::at("elements", "expected 1 to 400 elements"))?;
    let mut tree = Tree {
        elements,
        visited: HashSet::new(),
        keys_by_path: HashMap::new(),
    };
    let root = tree.node(&document["root"], "root", "root", 1)?;
    if tree.visited.len() != elements.len() {
        return Err(Invalid::at(
            "elements",
            "all elements must be reachable from the root",
        ));
    }
    let mut canonical = Map::from_iter([
        ("schema".to_owned(), Value::from(SCHEMA)),
        ("root".to_owned(), root),
    ]);
    for key in ["title", "summary", "presentation", "icon"] {
        if let Some(value) = document.get(key) {
            canonical.insert(key.to_owned(), value.clone());
        }
    }
    let canonical = Value::Object(canonical);
    super::validate(&canonical).map_err(|error| tree.input_error(error))?;
    Ok(canonical)
}

#[cfg(test)]
mod tests {
    use super::super::interactions;
    use super::*;
    use serde_json::json;

    fn experiment_input() -> Value {
        json!({
            "schema":"cowboy.widget/json-render/1",
            "title":"Deploy",
            "root":"report",
            "elements":{
                "report":{"type":"stack","props":{},"children":["checks","progress","decision"]},
                "checks":{"type":"table","props":{"columns":["Check","State"],"rows":[["Lint","OK"],["Tests","Running"]]}},
                "progress":{"type":"progress","props":{"label":"Checks","value":0.5}},
                "decision":{"type":"choice","props":{"label":"Next action","options":[
                    {"value":"wait","label":"Wait"},{"value":"stop","label":"Stop"}]}}
            }
        })
    }

    #[test]
    fn generation_arms_have_the_same_canonical_render_and_action() {
        let nested = json!({
            "schema":"cowboy.widget/1",
            "title":"Deploy",
            "root":{"type":"stack","id":"report","children":[
                {"type":"table","id":"checks","columns":["Check","State"],"rows":[["Lint","OK"],["Tests","Running"]]},
                {"type":"progress","id":"progress","label":"Checks","value":0.5},
                {"type":"choice","id":"decision","label":"Next action","options":[
                    {"value":"wait","label":"Wait"},{"value":"stop","label":"Stop"}]}
            ]}
        });
        let a = prepare_input(&nested).unwrap();
        let b = prepare_input(&experiment_input()).unwrap();
        assert_eq!(a, b);
        let decision = interactions::decide(&b, "w1", 1, "decision", &["wait".into()]).unwrap();
        assert_eq!(decision.labels, ["Wait"]);
    }

    #[test]
    fn rejects_invalid_graphs_and_maps_invalid_fields_to_model_input() {
        let mut input = experiment_input();
        input["elements"]["decision"]["props"]["label"] = json!("wrong\nlabel");
        assert_eq!(
            prepare_input(&input).unwrap_err().path,
            "elements.decision.props.label"
        );
        let mut input = experiment_input();
        input["elements"]["report"]["children"] = json!(["report"]);
        assert_eq!(
            prepare_input(&input).unwrap_err().path,
            "elements.report.children[0]"
        );
        input["elements"]["report"]["children"] = json!(["checks", "checks"]);
        assert_eq!(
            prepare_input(&input).unwrap_err().path,
            "elements.report.children[1]"
        );
        input["elements"]["report"]["children"] = json!(["missing"]);
        assert_eq!(
            prepare_input(&input).unwrap_err().path,
            "elements.report.children[0]"
        );
        input["elements"]["report"]["children"] = json!(["checks"]);
        assert_eq!(prepare_input(&input).unwrap_err().path, "elements");
        let mut input = experiment_input();
        input["elements"]["decision"]["on"] = json!({"press":"external"});
        assert_eq!(prepare_input(&input).unwrap_err().path, "elements.decision");
    }
}
