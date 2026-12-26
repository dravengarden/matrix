//! Read the bounded subset of the generated T1 IR used by operations.
//! Unsupported shapes, including view numbers, fail registration.
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Schema {
    version: u8,
    namespace: String,
    types: BTreeMap<String, Shape>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Field {
    name: String,
    #[serde(rename = "type")]
    ty: String,
    optional: bool,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
enum Shape {
    Int { min: i64, max: i64 },
    Bool,
    Text { max: usize },
    Const { value: String },
    Nullable { item: String },
    List { item: String, max: usize },
    Object { fields: Vec<Field> },
    Union { variants: Vec<String> },
}

pub(super) struct Descriptor {
    types: BTreeMap<String, Shape>,
    state: String,
    pub operations: BTreeMap<String, String>,
    pub prefix: String,
    pub fingerprint: String,
}

pub(super) fn name(s: &str) -> bool {
    s.len() <= 64
        && s.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

impl Schema {
    fn object(&self, ty: &str) -> Result<&[Field]> {
        match self.types.get(ty) {
            Some(Shape::Object { fields }) => Ok(fields),
            _ => bail!("expected object"),
        }
    }

    // Memoize depths to bound work on shared subgraphs. No recursive types.
    fn depth<'a>(
        &'a self,
        ty: &'a str,
        path: usize,
        seen: &mut BTreeMap<&'a str, usize>,
    ) -> Result<usize> {
        ensure!(path <= 24, "descriptor too deep");
        if let Some(&depth) = seen.get(ty) {
            ensure!(depth != 0, "recursive type");
            return Ok(depth);
        }
        seen.insert(ty, 0);
        let mut depth = 1;
        let mut child = |key: &'a str| -> Result<()> {
            depth = depth.max(1 + self.depth(key, path + 1, seen)?);
            Ok(())
        };
        match self.types.get(ty).context("unknown type")? {
            Shape::Int { min, max } => ensure!(
                *min >= -9_007_199_254_740_991 && min <= max && *max <= 9_007_199_254_740_991,
                "bad integer bounds"
            ),
            Shape::Text { max } => ensure!(*max <= 1_048_576, "oversized text"),
            Shape::Bool | Shape::Const { .. } => (),
            Shape::List { item, max } => {
                ensure!(*max <= 8192, "oversized list");
                child(item)?;
            }
            Shape::Nullable { item } => child(item)?,
            Shape::Object { fields } => {
                let mut names = BTreeSet::new();
                ensure!(fields.len() <= 256, "oversized object");
                for field in fields {
                    ensure!(names.insert(&field.name), "repeated field");
                    child(&field.ty)?;
                }
            }
            Shape::Union { variants } => {
                ensure!(
                    !variants.is_empty() && variants.len() <= 256,
                    "invalid union"
                );
                for v in variants {
                    child(v)?;
                }
            }
        }
        ensure!(depth <= 24, "descriptor too deep");
        seen.insert(ty, depth);
        Ok(depth)
    }
}

impl Descriptor {
    pub fn read(prefix: &str, bytes: &[u8]) -> Result<Self> {
        ensure!(bytes.len() <= 256 * 1024, "oversized descriptor");
        let schema: Schema = serde_json::from_slice(bytes)?;
        ensure!(
            schema.version == 1 && !schema.namespace.is_empty() && schema.types.len() <= 1024,
            "invalid descriptor"
        );
        let mut seen = BTreeMap::new();
        for key in schema.types.keys() {
            schema.depth(key, 1, &mut seen)?;
        }
        let root = schema.object("Contract")?;
        ensure!(root.len() == 2, "operations cannot declare effects");
        let entry = |key| {
            root.iter()
                .find(|f| f.name == key && !f.optional)
                .map(|f| f.ty.clone())
                .context("missing entry")
        };
        let state = entry("state")?;
        let command = entry("command")?;
        let Some(Shape::Union { variants }) = schema.types.get(&command) else {
            bail!("missing tagged commands")
        };
        ensure!(
            schema
                .types
                .iter()
                .all(|(ty, shape)| !matches!(shape, Shape::Union { .. }) || ty == &command),
            "unsupported nested union"
        );
        let mut operations = BTreeMap::new();
        for variant in variants {
            let fields = schema.object(variant)?;
            let tag = fields.first().context("missing tag")?;
            ensure!(tag.name == "tag" && !tag.optional, "invalid tag");
            let Some(Shape::Const { value }) = schema.types.get(&tag.ty) else {
                bail!("nonconstant tag")
            };
            ensure!(
                name(value) && operations.insert(value.clone(), variant.clone()).is_none(),
                "ambiguous operation"
            );
            ensure!(
                fields.iter().any(|f| f.name == "nowMs" && !f.optional),
                "missing host time"
            );
        }
        Ok(Self {
            types: schema.types,
            state,
            operations,
            prefix: prefix.to_owned(),
            fingerprint: crate::digest::hex_sha256(bytes),
        })
    }

    pub fn selects(&self, command: &str) -> bool {
        matches!(&self.types[command], Shape::Object{fields} if fields.iter().any(|f| f.name == "items"))
    }

    pub fn answer(&self, value: &Value) -> bool {
        self.fits(&self.state, value)
    }

    pub fn fits(&self, ty: &str, v: &Value) -> bool {
        match &self.types[ty] {
            Shape::Bool => v.is_boolean(),
            Shape::Text { max } => v.as_str().is_some_and(|s| s.chars().count() <= *max),
            Shape::Int { min, max } => v.as_i64().is_some_and(|n| n >= *min && n <= *max),
            Shape::Const { value } => v.as_str() == Some(value.as_str()),
            Shape::Nullable { item } => v.is_null() || self.fits(item, v),
            Shape::List { item, max } => v
                .as_array()
                .is_some_and(|a| a.len() <= *max && a.iter().all(|v| self.fits(item, v))),
            Shape::Object { fields } => v.as_object().is_some_and(|o| {
                o.len() <= fields.len()
                    && fields
                        .iter()
                        .all(|f| o.get(&f.name).map_or(f.optional, |v| self.fits(&f.ty, v)))
                    && o.keys().all(|key| fields.iter().any(|f| f.name == *key))
            }),
            // Dispatch the command union once, by its host-selected tag.
            Shape::Union { .. } => false,
        }
    }
}
