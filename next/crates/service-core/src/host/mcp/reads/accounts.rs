//! Account labels and state only. No login records, paths or diagnostics.
use super::*;
use std::sync::Weak;
family!(
    "accounts",
    ["accounts.list", "accounts.usage"],
    |_: &Door| true,
    r#"export interface AccountList{registry:{revision:number;accounts:{id:string;provider_id:string;label:string;enabled:boolean;revoking:boolean}[];defaults:Record<string,string>};retired_default_providers:string[];session_admission:string;session_providers:string[]}
export interface Cowboy{accounts: {usage(account_id:string):Promise<unknown>;list():Promise<AccountList>}}"#
);
pub struct Account {
    pub provider: String,
    pub(super) enabled: bool,
    pub(super) login: Option<Weak<crate::host::storage::login::Login>>,
    pub(super) primary: bool,
    /// The account of which this is one place more. It carries the name.
    pub(super) named: Option<String>,
}
impl Sources {
    pub fn label<'a>(&'a self, given: &'a Names, id: &'a str) -> &'a str {
        given
            .get(self.named(id))
            .or(self.names["accounts"][id].as_str())
            .unwrap_or(id)
    }
    /// The account that carries the name of this one.
    pub fn named<'a>(&'a self, id: &'a str) -> &'a str {
        let account = self.accounts.get(id).and_then(|a| a.named.as_deref());
        account.unwrap_or(id)
    }
}
/// Whether it is signed in, and whether work may start on it.
pub fn state(a: &Account) -> (bool, bool) {
    let login = a.login.as_ref().and_then(Weak::upgrade);
    let ready = login.is_some_and(|login| login.current().is_some());
    (ready, ready && a.enabled)
}
impl Reader<'_> {
    pub(super) fn label<'a>(&'a self, id: &'a str) -> &'a str {
        self.door.sources.label(&self.given, id)
    }
    pub(super) fn quota(&self, id: &str, a: &Account) -> Read {
        let Some(g) = a
            .login
            .as_ref()
            .and_then(Weak::upgrade)
            .and_then(|l| l.usage_login())
            .filter(|_| a.enabled)
        else {
            return Ok(Value::Null);
        };
        let q = crate::join::quota::latest(self.tx, id, g).map_err(|_| "unavailable")?;
        Ok(json!(q))
    }
}
fn read(r: &Reader, op: &str, args: &Value) -> Read {
    let accounts = &r.door.sources.accounts;
    if op == "accounts.usage" {
        only_keys(args, &["account_id"])?;
        let id = arg_str(args, "account_id")?;
        let a = accounts.get(id).ok_or("account_unavailable")?;
        let quota = super::usage::limits(&a.provider, &r.quota(id, a)?);
        let mut out = json!({"account_id":id,"provider_id":a.provider,"refreshing":false});
        if !quota.is_null() {
            out["usage"] = quota;
            if let Some(state) = r.refresh.get(id) {
                out["refreshing"] = json!(state.busy);
                out["usage"]["refresh"] = super::usage::schedule(state);
            }
        }
        return Ok(out);
    }
    only_keys(args, &[])?;
    let mut defaults = json!({});
    let mut providers = std::collections::BTreeSet::new();
    let rows=accounts.iter().map(|(id,a)|{
 if a.enabled{providers.insert(&a.provider);if a.primary{defaults[&a.provider]=json!(id);}}
 json!({"id":id,"provider_id":a.provider,"label":r.label(id),"enabled":a.enabled,"revoking":false})
 }).collect::<Vec<_>>();
    Ok(
        json!({"registry":{"revision":r.given.revision,"accounts":rows,"defaults":defaults},"session_admission":if providers.is_empty(){"not_enabled"}else{"enabled"},"session_providers":providers,"retired_default_providers":[]}),
    )
}
