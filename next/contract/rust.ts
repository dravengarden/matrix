import { readFileSync } from "node:fs";
import { check, type Descriptor, type Shape } from "./ir.ts";

function pascal(s: string): string {
  return s.split("_").map((part) => part.charAt(0).toUpperCase() + part.slice(1)).join("");
}

const serialize = "#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]";
const derive = serialize + "\n#[derive(serde::Deserialize)]";

function validate(d: Descriptor, type: string, field: string, value: string, borrowed = false): string {
  const reference = borrowed ? value : "&" + value;
  const t = d.types[type];
  check(t !== undefined, "unknown type " + type);
  const guard = (condition: string, rule: string, actual: string): string =>
    'if ' + condition + ' { return Err(serde::de::Error::custom(format!("' +
    field + ': expected ' + rule + ', got {:?}", ' + actual + '))); }';
  switch (t.kind) {
    case "token":
      return guard(value + ".len() > " + t.max + " || !" + value +
        ".starts_with(|c: char| " + JSON.stringify(t.first) + ".contains(c)) || !" +
        value + ".chars().skip(1).all(|c| " + JSON.stringify(t.rest) + ".contains(c))",
        type + " token up to " + t.max, value);
    case "json":
      return guard("!valid_json(" + reference + ", 0) || serde_json::to_vec(" +
        reference + ").map_or(true, |bytes| bytes.len() > " + t.max + ")",
        "bounded JSON", '"invalid JSON"');
    case "int":
      return guard("!(" + t.min + "..=" + t.max + ").contains(" + reference + ")",
        t.min + "..=" + t.max, value);
    case "text":
    case "list": {
      const length = value + (t.kind === "text" ? ".chars().count()" : ".len()");
      const limit = guard(length + " > " + t.max, "length <= " + t.max, length);
      if (t.kind === "text") return t.nonblank === true
        ? limit + guard(value + ".trim().is_empty()", "nonblank text", length)
        : limit;
      const item = validate(d, t.item, field + "[]", "item", true);
      return item === "" ? limit : limit + "for item in " + reference + " {" + item + "}";
    }
    case "object":
    case "const":
    case "enum":
    case "union":
    case "bool":
      return "";
    case "int64":
    case "finite":
    case "ref":
    case "nullable":
    case "map":
      throw new Error("unsupported Rust shape for " + type);
  }
}

function model(d: Descriptor, name: string, shape: Extract<Shape, {kind:"object"}>): string {
  const fields = shape.fields.map((f) => ({ ...f, ident: f.name === "type" ? "r#type" : f.name }));
  const types = fields.map((f) => f.ident + ": " + (f.optional ? "Option<" + f.type + ">" : f.type) + ",");
  const output = fields.map((f,i) => (f.optional ? '#[serde(skip_serializing_if="Option::is_none")] ' : "") + "pub " + types[i]);
  const input = fields.map((f,i) => (f.optional ? '#[serde(default, deserialize_with="present")] ' : "") + types[i]);
  const checks = fields.map((f) => {
    const path = "wire." + f.ident;
    const rule = validate(d, f.type, name + "." + f.name, f.optional ? "value" : path, f.optional);
    return f.optional && rule !== "" ? "for value in " + path + ".as_slice() {" + rule + "}" : rule;
  });
  const secret = (type: string): boolean => {
    const t = d.types[type];
    return t?.kind === "text" && t.secret === true;
  };
  const hidden = shape.fields.some((f) => secret(f.type));
  const debug = !hidden ? "" : "impl std::fmt::Debug for " + name + " {\n" +
    "fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {\n" +
    "f.debug_struct(" + JSON.stringify(name) + ")" + fields.map((f) =>
      ".field(" + JSON.stringify(f.name) + ", &" + (secret(f.type) ? 'format_args!("hidden")' : "self." + f.ident) + ")").join("") +
    ".finish()}}\n";
  return (hidden ? serialize.replace("Debug, ", "") : serialize) + "\npub struct " + name + " {" + output.join("\n") + "}\n" + debug +
    "impl<'de> serde::Deserialize<'de> for " + name + " {\n" +
    "fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {\n" +
    "#[derive(serde::Deserialize)] #[serde(deny_unknown_fields)] struct Wire {" + input.join("\n") + "}\n" +
    "let wire: Wire = object(d)?;\n" + checks.join("\n") +
    "Ok(Self {" + fields.map((f) => f.ident + ": wire." + f.ident + ",").join("\n") + "})}}";
}

function declaration(d: Descriptor, name: string, shape: Shape): string {
  switch (shape.kind) {
    case "json":
      return "pub type " + name + " = serde_json::Value;";
    case "text":
    case "token":
      return "pub type " + name + " = String;";
    case "int":
      check(shape.min >= 0, "expected unsigned integer");
      return "pub type " + name + " = u64;";
    case "list":
      return "pub type " + name + " = Vec<" + shape.item + ">;";
    case "const":
    case "enum": {
      const values = shape.kind === "const" ? [shape.value] : shape.values;
      const fields = values.map((v) => {
        check(/^[a-z][a-z0-9_]*$/.test(v), "invalid wire variant");
        return '#[serde(rename = "' + v + '")] ' + pascal(v) + ",";
      });
      return derive + '\n#[serde(try_from="String")] pub enum ' + name + " {" + fields.join("\n") + "}\n" +
        "impl TryFrom<String> for " + name + " {type Error=String; fn try_from(value:String) -> Result<Self,String>{ match value.as_str() {" +
        values.map((v) => '"' + v + '" => Ok(Self::' + pascal(v) + '),').join("\n") +
        '_ => Err(format!("expected ' + name + ', got {:?}",value)),}}}';
    }
    case "union":
      return derive + "\n#[serde(untagged)]\npub enum " + name + " {" +
        shape.variants.map((v) => v + "(" + v + "),").join("\n") + "}";
    case "object":
      return model(d, name, shape);
    case "bool":
      return "pub type " + name + " = bool;";
    case "finite":
    case "int64":
    case "map":
    case "nullable":
    case "ref":
      throw new Error("unsupported Rust shape for " + name);
  }
}

export function rust(d: Descriptor): string {
  const json = Object.values(d.types).some(t => t.kind === "json") ? `
pub(crate) fn valid_json(value: &serde_json::Value, depth: usize) -> bool {
    depth <= 32 && match value {
        serde_json::Value::Array(a) => a.iter().all(|v| valid_json(v, depth+1)),
        serde_json::Value::Object(o) => o.values().all(|v| valid_json(v, depth+1)),
        serde_json::Value::Number(n) => n.as_f64().is_some_and(|v| v.abs() <= 9007199254740991.0),
        _ => true,
    }
}
` : "";
  const source = `// Generated from contract.tsp. Do not edit.
${readFileSync(new URL("./object.rs", import.meta.url), "utf8")}
fn present<'de, T: serde::Deserialize<'de>, D: serde::Deserializer<'de>>(d: D) -> Result<Option<T>, D::Error> {
  T::deserialize(d).map(Some)
}
` + json + Object.entries(d.types).map(([k,v]) => declaration(d,k,v)).join("\n\n");
  const result = Bun.spawnSync(["rustfmt", "--edition", "2024"], { stdin: Buffer.from(source) });
  check(result.success, result.stderr.toString());
  return result.stdout.toString();
}
