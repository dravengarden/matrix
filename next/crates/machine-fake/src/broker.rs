//! Scripted counterpart of machine_broker/{hibernation,crashed_drain}.rs
//! and account_unit/serialized.rs at cfa7a65024. No process or disk access.
use super::*;
use serde_json::json;

#[derive(Default)]
pub(super) struct Broker {
    workers: BTreeMap<String, Value>,
    refusal: Option<(String, bool)>,
    deleted: BTreeSet<String>,
    replies: Vec<String>,
}
fn frame(body: Value) -> String {
    json!({"type":"runtime","frame":body}).to_string()
}
fn blocked(w: &Value) -> bool {
    let pins = if w["reports_worker_pins"] == true {
        &w["worker_pinned_background_tasks"]
    } else {
        &w["background_tasks"]
    };
    pins != 0
        || !w["current_turn_id"].is_null()
        || w["native_cycle_active"] == true
        || !w["native_cycle_id"].is_null()
        || w["pending_prompt_count"] != 0
        || !w["pending_permissions"]
            .as_array()
            .is_some_and(Vec::is_empty)
}
impl Broker {
    fn snapshot(&mut self, w: &Value) {
        if let Some(s) = w["session_id"].as_str() {
            if w["worker_epoch"] == format!("broker-{s}") || w["state"] == "exited" {
                self.workers.remove(s);
            } else {
                self.workers.insert(s.into(), w.clone());
            }
        }
    }
    pub(super) fn observe(&mut self, text: &str) {
        let Ok(raw) = serde_json::from_str::<Value>(text) else {
            return;
        };
        let f = &raw["frame"];
        match f["type"].as_str() {
            Some("welcome") => {
                self.workers.clear();
                for w in f["workers"].as_array().into_iter().flatten() {
                    self.snapshot(w);
                }
            }
            Some("snapshot") => self.snapshot(&f["worker"]),
            Some("worker_event") => {
                let Some(w) = f["session_id"]
                    .as_str()
                    .and_then(|s| self.workers.get_mut(s))
                else {
                    return;
                };
                if w["worker_epoch"] != f["worker_epoch"] {
                    return;
                }
                w["last_runtime_seq"] = f["runtime_seq"].clone();
                let e = &f["event"];
                match e["event"].as_str() {
                    Some("turn_started" | "undelivered_prompt") => {
                        if e["event"] == "turn_started" {
                            w["current_turn_id"] = e["turn_id"].clone();
                        }
                        w["pending_prompt_count"] = json!(
                            w["pending_prompt_count"]
                                .as_u64()
                                .unwrap_or_default()
                                .saturating_sub(1)
                        );
                    }
                    Some("turn_ended") if w["current_turn_id"] == e["turn_id"] => {
                        w["current_turn_id"] = Value::Null
                    }
                    Some("permission_request") => {
                        if let Some(open) = w["pending_permissions"].as_array_mut()
                            && !open.contains(&e["request_id"])
                        {
                            open.push(e["request_id"].clone());
                        }
                    }
                    Some("permission_resolved") => {
                        if let Some(open) = w["pending_permissions"].as_array_mut() {
                            open.retain(|id| id != &e["request_id"]);
                        }
                    }
                    Some("update") if e["update"]["sessionUpdate"] == "cowboy_background_tasks" => {
                        w["background_tasks"] = e["update"]["count"].clone();
                        if w["reports_worker_pins"] == true {
                            w["worker_pinned_background_tasks"] = e["update"]["workerPins"].clone();
                        }
                    }
                    Some("status") => w["state"] = e["state"].clone(),
                    _ => {}
                }
            }
            _ => {}
        }
    }
    pub(super) fn command(&mut self, c: &Value) {
        let cmd = c["command"].as_str().unwrap_or_default();
        let s = c["session_id"]
            .as_str()
            .or_else(|| c["session"]["session_id"].as_str())
            .unwrap_or_default();
        let id = c["command_id"]
            .as_str()
            .map_or_else(|| format!("ensure:{s}"), str::to_owned);
        let ack = |reason: Option<&str>| {
            frame(
                json!({"type":"command_ack","session_id":s,"command_id":id,"accepted":reason.is_none(),"reason":reason}),
            )
        };
        if self.deleted.contains(s) {
            self.replies.push(ack(Some("session was deleted")));
            return;
        }
        let reason = match cmd {
            "prompt" => {
                let Some(w) = self.workers.get_mut(s) else {
                    return;
                };
                if w["worker_epoch"] != c["expected_worker_epoch"] || w["state"] != "running" {
                    return;
                }
                // The worker reports the pending queue before accepting the
                // command. Turn events follow independently, with no idle snapshot.
                w["pending_prompt_count"] =
                    json!(w["pending_prompt_count"].as_u64().unwrap_or_default() + 1);
                self.replies
                    .push(frame(json!({"type":"snapshot","worker":w})));
                None
            }
            "ensure_session" => {
                let Some((reason, placeholder)) = self.refusal.take() else {
                    return;
                };
                if placeholder {
                    self.replies.push(frame(json!({"type":"snapshot","worker":{
                    "session_id":s,"worker_epoch":format!("broker-{s}"),"generation":c["session"]["generation"],
                    "state":"crashed","exit_detail":reason,"last_runtime_seq":0,"pending_permissions":[],
                    "delivery_controls":{"version":1,"next_checkpoint":false},
                    "pending_prompt_count":0,"supports_current_turn":false,"drain_requested":false
                    }})));
                }
                self.replies.push(ack(Some(&reason)));
                return;
            }
            "stop_session" => {
                if !id.starts_with("reset-") {
                    self.deleted.insert(s.into());
                }
                self.workers.remove(s);
                None
            }
            "hibernate_session" => match self.workers.get(s) {
                None => Some("session has no live worker"),
                Some(w) if c["expected_worker_epoch"] != w["worker_epoch"] => {
                    Some("worker epoch changed before hibernation")
                }
                Some(w) if w["state"] != "running" || blocked(w) => Some("session is busy"),
                Some(_) => {
                    let mut w = self.workers.remove(s).unwrap();
                    w["state"] = json!("exited");
                    w["exit_detail"] = json!("hibernated");
                    self.replies
                        .push(frame(json!({"type":"snapshot","worker":w})));
                    None
                }
            },
            "drain_crashed_worker" => match self.workers.get(s) {
                None => Some("no live worker attached for session"),
                Some(w) if w["worker_epoch"] != c["worker_epoch"] => {
                    Some("worker epoch changed before crashed drain")
                }
                Some(w)
                    if w["state"] != "crashed"
                        || blocked(w)
                        || w["uncertain_effect"]["sequence"].as_u64().is_some_and(|n| {
                            c["acknowledged_uncertain_sequence"]
                                .as_u64()
                                .unwrap_or_default()
                                < n.max(1)
                        })
                        || w["crashed_drain_active"] == true =>
                {
                    Some("crashed worker still has active or uncertain work")
                }
                Some(_) => {
                    let w = self.workers.remove(s).unwrap();
                    self.replies.push(ack(None));
                    self.replies.push(frame(json!({"type":"crashed_worker_drained","session_id":s,"worker_epoch":w["worker_epoch"],"agent_no":w["agent_no"]})));
                    return;
                }
            },
            _ => return,
        };
        self.replies.push(ack(reason));
    }
}
impl Machine {
    pub fn refuse_start(&self, reason: &str, placeholder: bool) {
        self.store.0.lock().unwrap().broker.refusal = Some((reason.to_owned(), placeholder));
    }
    /// Allow the script to drop or delay a broker reply independently of the write.
    pub fn replies(&self) -> Vec<String> {
        std::mem::take(&mut self.store.0.lock().unwrap().broker.replies)
    }
}
#[test]
fn deletion_survives_another_ensure_and_reset_does_not_delete() {
    for id in ["stop", "reset-x"] {
        let mut b = Broker::default();
        b.command(&json!({"command":"stop_session","command_id":id,"session_id":"n-a"}));
        b.command(&json!({"command":"ensure_session","session":{"session_id":"n-a"}}));
        assert_eq!(
            b.replies.last().unwrap().contains("session was deleted"),
            id == "stop"
        );
    }
}

#[test]
fn a_control_needs_the_matching_idle_worker_and_known_pins() {
    for (cmd, state) in [
        ("hibernate_session", "running"),
        ("drain_crashed_worker", "crashed"),
    ] {
        let request = json!({"command":cmd,"session_id":"n-a","command_id":"one","worker_epoch":"w","expected_worker_epoch":"w","acknowledged_uncertain_sequence":0});
        let mut b = Broker::default();
        b.command(&request);
        assert!(b.replies.pop().unwrap().contains("no live worker"));
        let w = json!({"session_id":"n-a","worker_epoch":"w","state":state,"pending_permissions":[],"pending_prompt_count":0,"background_tasks":0});
        for (key, value) in [
            ("worker_epoch", json!("other")),
            ("state", json!("busy")),
            ("current_turn_id", json!("turn")),
            ("pending_permissions", json!(["question"])),
            ("pending_prompt_count", json!(1)),
            ("background_tasks", Value::Null),
            ("background_tasks", json!(1)),
            ("reports_worker_pins", json!(true)),
            ("native_cycle_id", json!("cycle")),
            ("native_cycle_active", json!(true)),
            ("uncertain_effect", json!({"sequence":1})),
            ("crashed_drain_active", json!(true)),
        ] {
            if state == "running" && matches!(key, "uncertain_effect" | "crashed_drain_active") {
                continue;
            }
            let mut busy = w.clone();
            busy[key] = value;
            b.snapshot(&busy);
            b.command(&request);
            let reply = b.replies.pop().unwrap();
            assert_eq!(
                serde_json::from_str::<Value>(&reply).unwrap()["frame"]["accepted"],
                false,
                "{cmd} {key}"
            );
            assert!(b.workers.contains_key("n-a"));
        }
        b.snapshot(&w);
        b.command(&request);
        assert_eq!(b.replies.len(), 2);
        assert!(!b.workers.contains_key("n-a"));
        assert!(b.deleted.is_empty());
    }
}

#[test]
fn worker_controls_follow_events_without_new_snapshots() {
    let mut b = Broker::default();
    b.snapshot(&json!({"session_id":"n-a","worker_epoch":"w","state":"running","pending_permissions":[],"background_tasks":0,"pending_prompt_count":1}));
    let mut send = |e: Value| {
        b.observe(&frame(
            json!({"type":"worker_event","session_id":"n-a","worker_epoch":"w","event":e}),
        ))
    };
    send(json!({"event":"undelivered_prompt","command_id":"one"}));
    send(json!({"event":"permission_request","request_id":"one"}));
    send(json!({"event":"permission_request","request_id":"two"}));
    send(json!({"event":"permission_resolved","request_id":"one"}));
    send(json!({"event":"update","update":{"sessionUpdate":"cowboy_background_tasks","count":1}}));
    let w = &b.workers["n-a"];
    assert_eq!(w["pending_prompt_count"], 0);
    assert_eq!(w["pending_permissions"], json!(["two"]));
    assert_eq!(w["background_tasks"], 1);
}
