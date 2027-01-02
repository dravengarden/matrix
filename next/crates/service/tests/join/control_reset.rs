//! A banked reset belongs to a person in a browser. The account of this
//! service has no shared sign-in, so that nothing could be spent here.
use super::*;

const RESETS: &str = "/v1/settings/resets";

#[tasks::test]
#[ignore = "staged service"]
async fn only_a_person_in_a_browser_uses_a_reset() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = ready(root.path(), |v| {
        for flag in ["settings_usage", "settings_quota", "settings_reset"] {
            v[flag] = json!(true);
        }
    })
    .await?;
    let me = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let (status, list) = r
        .host
        .request_method("GET", NAME, RESETS, None, &me)
        .await?;
    assert_eq!(status, 200, "{list}");
    let list: Value = serde_json::from_str(&list)?;
    let accounts = list["accounts"].as_object().context("no accounts")?;
    let (account, row) = accounts.iter().next().context("no account")?;
    assert_eq!(row["why"], "account_reset_unsupported");
    let path = format!("{RESETS}/{account}");
    let body =
        |word: &str, credit: &str| json!({"confirm":word,"expected_credit_id":credit}).to_string();
    let token = admin(&r.cfg, "issue", "host", "fixture").await?;
    let bearer = format!("Authorization: Bearer {token}\r\n");
    let foreign = "Origin: https://other.invalid\r\nCookie: __Host-session=synthetic\r\n";
    for headers in [bearer.as_str(), "", foreign] {
        let full = body("confirm", "c-1");
        let (status, text) = r
            .host
            .request_method("POST", NAME, &path, Some(&full), headers)
            .await?;
        assert!(matches!(status, 401 | 403), "{status} {text}");
    }
    for (word, credit, code) in [
        ("", "c-1", "reset_confirmation_required"),
        ("Confirm", "c-1", "reset_confirmation_required"),
        ("confirm", "not one", "reset_credit_invalid"),
        ("confirm", "c-1", "account_reset_unsupported"),
    ] {
        let full = body(word, credit);
        let (status, text) = r
            .host
            .request_method("POST", NAME, &path, Some(&full), &me)
            .await?;
        assert_eq!(status, 422, "{text}");
        assert!(text.contains(code), "{text}");
    }
    // No tool of an agent names it.
    for action in ["usage.reset", "accounts.reset", "resets.use"] {
        let no = r
            .ask("n-a", action, action, json!({"account":account}))
            .await?;
        assert_eq!(no["state"], "error", "{no}");
        let code = no["error"]["code"].as_str().unwrap_or_default();
        assert!(
            matches!(code, "capability_disabled" | "unknown_operation"),
            "{no}"
        );
    }
    r.host.stop().await
}
