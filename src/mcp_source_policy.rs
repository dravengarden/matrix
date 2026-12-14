//! Check only structured selections. Never interpret arbitrary result text as
//! authority or forward an unrecognized selector to a signed server.
use crate::mcp_binding::Binding;
use serde_json::Value;

fn selected(binding: &Binding, fields: &Value) -> bool {
    let allows = |source: &Value| {
        source
            .as_str()
            .is_some_and(|s| binding.sources.iter().any(|v| v == s))
    };
    fields.get("source").is_none_or(allows)
        && fields.get("sources").is_none_or(|sources| {
            sources
                .as_array()
                .is_some_and(|items| items.iter().all(allows))
        })
}

pub fn request(binding: &Binding, message: &Value) -> bool {
    if message["method"] != "tools/call" {
        return true;
    }
    let params = &message["params"];
    params["name"]
        .as_str()
        .is_some_and(|name| binding.tools.iter().any(|t| t == name))
        && selected(binding, &params["arguments"])
        && selected(binding, &params["_meta"])
}

pub fn delivery(binding: &Binding, response: &Value) -> bool {
    let result = &response["result"];
    selected(binding, &result["_meta"]) && selected(binding, &result["structuredContent"])
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn no_implicit_sources_in_either_direction() {
        let mut binding:Binding=serde_json::from_value(json!({"name":"reports","server":{"plugin_id":"reports","generation_digest":format!("sha256:{}","a".repeat(64))},"tools":["list"]})).unwrap();
        let call =
            |args: Value| json!({"method":"tools/call","params":{"name":"list","arguments":args}});
        let reply = json!({"result":{"_meta":{"sources":["public"]}}});
        assert!(request(&binding, &call(json!({}))));
        assert!(!request(&binding, &call(json!({"source":"public"}))));
        assert!(!delivery(&binding, &reply));
        binding.sources.push("public".into());
        assert!(request(&binding, &call(json!({"source":"public"}))));
        assert!(delivery(&binding, &reply));
        assert!(!request(
            &binding,
            &call(json!({"sources":["public","other"]}))
        ));
        assert!(!request(&binding, &call(json!({"source":null}))));
        assert!(!delivery(
            &binding,
            &json!({"result":{"structuredContent":{"source":"other"}}})
        ));
    }
}
