//! Reuse only this account's own worker report for the same pinned release.
//! Effort choices describe the current model, never its siblings.
use super::*;

fn names(option: &Value) -> Vec<Value> {
    let Some(items) = option["options"].as_array() else {
        return vec![];
    };
    items
        .iter()
        .filter_map(|o| {
            let value = o["value"]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 256)?;
            let name = o["name"]
                .as_str()
                .filter(|s| s.len() <= 256)
                .unwrap_or(value);
            Some(json!({"value":value,"name":name}))
        })
        .collect()
}

fn models(report: &Value) -> Option<Value> {
    let options = report["options"].as_array()?;
    let model = options.iter().find(|o| o["id"] == "model")?;
    let mut list = names(model);
    if list.is_empty() || list.len() > 128 {
        return None;
    }
    if let Some(effort) = options.iter().find(|o| o["id"] == "reasoning_effort")
        && let Some(current) = list
            .iter_mut()
            .find(|m| m["value"] == model["currentValue"])
    {
        let choices = names(effort);
        if choices.len() <= 32 && choices.iter().any(|o| o["value"] == effort["currentValue"]) {
            current["efforts"] = Value::Array(choices);
            current["default"] = effort["currentValue"].clone();
        }
    }
    Some(Value::Array(list))
}

impl Joined {
    pub(crate) fn paid_models(&self, provider: &str) -> Result<Option<Value>> {
        let pin = self.catalog.pin(provider)?;
        self.db.read_with(|tx| {
            let mut query = tx.prepare(
                "SELECT s.session,s.registration FROM service_sessions s JOIN service_activity a USING(session)
                 ORDER BY a.changed DESC LIMIT 200")?;
            let mut rows = query.query([])?;
            while let Some(row) = rows.next()? {
                let reg:Registration=serde_json::from_slice(&row.get::<_,Vec<u8>>(1)?)?;
                if reg.provider == provider && reg.digest == pin.digest()
                    && reg.account().unwrap_or(&self.original) == self.scope
                    && let Some(report)=summary::latest(tx,&row.get::<_,String>(0)?,"config_options")?
                {
                    return Ok(models(&report));
                }
            }
            Ok(None)
        })
    }
}

#[test]
fn only_the_reported_model_gets_the_reported_efforts() {
    let report = json!({"options":[
        {"id":"model","currentValue":"a","options":[{"value":"a"},{"value":"b"}]},
        {"id":"reasoning_effort","currentValue":"low","options":[{"value":"low"}]}
    ]});
    let list = models(&report).unwrap();
    assert_eq!(list[0]["default"], "low");
    assert_eq!(list[0]["efforts"][0]["value"], "low");
    assert!(list[1].get("efforts").is_none());
    assert!(models(&json!({})).is_none());
}
