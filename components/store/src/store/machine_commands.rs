//! Controller commands for the two Machine administration CLI operations.
//! Enable only after the Controller route ships and the owner path is reviewed.
pub const ENABLED: bool = false;
pub const OWNER_PATH: &str = "/api/machines/owner-command";
pub const LOCAL_PATH: &str = "/v1/machines/emergency-command";

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(tag = "command", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    Enroll {
        machine_id: String,
        display_name: String,
        ttl_seconds: i64,
    },
    Revoke {
        machine_id: String,
    },
}
