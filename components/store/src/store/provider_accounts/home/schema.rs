//! Parents precede dependants. Select primary keys first, in declared order.
//! The remaining cells keep their storage order and opaque text.
use super::{CoreTables, Tables};

impl CoreTables for Tables {
    const NAME: &'static str = "account_registry";
    const STEPS: &'static [&'static str] = &[include_str!("schema.sql")];
}

pub(super) struct Table {
    pub name: &'static str,
    pub columns: &'static str,
    pub keys: usize,
    pub version: Option<usize>,
}

pub(super) const TABLES: &[Table] = &[
    Table {
        name: "browser_pending_navigations",
        columns: "request_id,owner_user_id,browser_key,machine_id,instance_id,incarnation,observed_at_ms,started_at_ms",
        keys: 1,
        version: None,
    },
    Table {
        name: "browser_placements",
        columns: "owner_user_id,account_id,machine_id,instance_id,profile_revision,last_open_ms",
        keys: 3,
        version: Some(4),
    },
    Table {
        name: "identity_link_operations",
        columns: "owner_user_id,operation_id,actor,request,before_id,after_id,result",
        keys: 2,
        version: None,
    },
    Table {
        name: "provider_account_grants",
        columns: "owner_user_id,operation_id,request_hash,value",
        keys: 2,
        version: None,
    },
    Table {
        name: "provider_account_operations",
        columns: "owner_user_id,operation_id,request_hash,result",
        keys: 2,
        version: None,
    },
    Table {
        name: "provider_account_agent_stops",
        columns: "owner_user_id,operation_id,session_id,agent_no,value",
        keys: 4,
        version: None,
    },
    Table {
        name: "provider_account_registries",
        columns: "owner_user_id,revision,value",
        keys: 1,
        version: Some(1),
    },
    Table {
        name: "account_metadata",
        columns: "owner_user_id,account_id,vendor,kind,credential_schema,custody,credential_lifecycle,identity_version,identity_scope,fingerprint,agent_initiated_use",
        keys: 2,
        version: None,
    },
    Table {
        name: "identities",
        columns: "owner_user_id,identity_id,vendor,handle,display_label,source_account_id,revision",
        keys: 2,
        version: Some(6),
    },
    Table {
        name: "entitlements",
        columns: "owner_user_id,entitlement_id,identity_id,vendor,kind,source_account_id,revision",
        keys: 2,
        version: Some(6),
    },
    Table {
        name: "identity_links",
        columns: "owner_user_id,member_identity_id,primary_identity_id,vendor",
        keys: 2,
        version: None,
    },
    Table {
        name: "provider_account_stops",
        columns: "owner_user_id,operation_id,session_id,value",
        keys: 3,
        version: None,
    },
    Table {
        name: "provider_accounts",
        columns: "owner_user_id,account_id,entitlement_id",
        keys: 2,
        version: None,
    },
    Table {
        name: "provider_browser_share_bindings",
        columns: "owner_user_id,share_id,family,member",
        keys: 3,
        version: None,
    },
    Table {
        name: "provider_browser_share_members",
        columns: "owner_user_id,member,share_id,family",
        keys: 2,
        version: None,
    },
    Table {
        name: "provider_browser_shares",
        columns: "owner_user_id,share_id,browser_key,label,created_ms,revision,deleting_ms,pending_reset",
        keys: 2,
        version: Some(5),
    },
    Table {
        name: "provider_grant_routes",
        columns: "commitment,owner_user_id,operation_id",
        keys: 1,
        version: None,
    },
    Table {
        name: "provider_legacy_browsers",
        columns: "owner_user_id,card_id",
        keys: 2,
        version: None,
    },
    Table {
        name: "provider_login_operations",
        columns: "owner_user_id,operation_id,request_hash,request_id,value",
        keys: 2,
        version: None,
    },
    Table {
        name: "provider_native_generations",
        columns: "owner_user_id,account_id,machine_id,generation",
        keys: 3,
        version: Some(3),
    },
    Table {
        name: "provider_native_login_renewals",
        columns: "owner_user_id,account_id,machine_id,generation,request_id,reason,observed_at_ms,active,cleared_at_ms,superseded_by_generation,finalized_generation",
        keys: 3,
        version: Some(3),
    },
    Table {
        name: "quota_pools",
        columns: "owner_user_id,quota_pool_id,entitlement_id,meter_kind,revision",
        keys: 2,
        version: Some(4),
    },
    Table {
        name: "quota_observation_pools",
        columns: "owner_user_id,quota_pool_id,meter,observed_at_ms,verified_pool_key",
        keys: 4,
        version: None,
    },
];

pub(super) const NAMES: [&str; TABLES.len()] = {
    let mut names = [""; TABLES.len()];
    let mut i = 0;
    while i < TABLES.len() {
        names[i] = TABLES[i].name;
        i += 1;
    }
    names
};

impl Table {
    pub(super) fn suffix(&self) -> &'static str {
        // Dispatch expects the owner's registry in core_account_registry_rows.
        if self.name == "provider_account_registries" {
            "rows"
        } else {
            self.name
        }
    }

    pub(super) fn ledger(&self) -> String {
        format!("core_account_registry_{}", self.suffix())
    }

    pub(super) fn select(&self, table: &str) -> String {
        let key = self
            .columns
            .split(',')
            .take(self.keys)
            .collect::<Vec<_>>()
            .join(",");
        format!(
            "SELECT json_array({}) FROM {table} ORDER BY {key}",
            self.columns
        )
    }

    pub(super) fn insert(&self, table: &str) -> String {
        let values = self
            .columns
            .split(',')
            .map(|_| "?")
            .collect::<Vec<_>>()
            .join(",");
        format!("INSERT INTO {table}({}) VALUES({values})", self.columns)
    }

    pub(super) fn key(&self, row: &[serde_json::Value]) -> String {
        serde_json::Value::Array(row[..self.keys].to_vec()).to_string()
    }
}
