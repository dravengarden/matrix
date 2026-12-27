import { check, type Descriptor, type Shape } from "./ir.ts";

function pascal(s: string): string {
  return s.split("_").map((part) => part.charAt(0).toUpperCase() + part.slice(1)).join("");
}

const derive = "#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]";

function declaration(name: string, shape: Shape): string {
  switch (shape.kind) {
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
      return derive + "\npub enum " + name + " {" + fields.join("\n") + "}";
    }
    case "union":
      return derive + "\n#[serde(untagged)]\npub enum " + name + " {" +
        shape.variants.map((v) => v + "(" + v + "),").join("\n") + "}";
    case "object":
      return derive + "\n#[serde(deny_unknown_fields)]\npub struct " + name + " {" +
        shape.fields.map((field) => {
          if (field.optional) return '#[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present")] pub ' +
            field.name + ": Option<" + field.type + ">,";
          return "pub " + field.name + ": " + field.type + ",";
        }).join("\n") + "}";
    case "bool":
    case "finite":
    case "int64":
    case "map":
    case "nullable":
    case "ref":
      throw new Error("unsupported Rust shape for " + name);
  }
}

export function rust(d: Descriptor): string {
  const source = `// Generated from contract.tsp. Do not edit.
fn present<'de, T: serde::Deserialize<'de>, D: serde::Deserializer<'de>>(d: D) -> Result<Option<T>, D::Error> {
  T::deserialize(d).map(Some)
}
` +
    Object.entries(d.types).map(([k,v]) => declaration(k,v)).join("\n\n");
  const result = Bun.spawnSync(["rustfmt", "--edition", "2024"], { stdin: Buffer.from(source) });
  check(result.success, result.stderr.toString());
  return result.stdout.toString();
}
