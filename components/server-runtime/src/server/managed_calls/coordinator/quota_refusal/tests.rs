use super::*;
use crate::server::agents::tests_support::package;
use crate::server::managed_calls::waiting_for::tests::{ACCOUNT, limit_gemini};
use crate::server::peer_notices::tests::fixture;

const MINUTE: i64 = 60 * 1000;

#[tokio::test]
async fn a_chosen_preset_whose_quota_is_used_up_for_hours_is_refused_at_once() {
    let fixture = fixture().await;
    let state = &fixture.state;
    let parent = fixture.add("parent", "claude-code", false).await;
    let catalog = &state.provider_catalog;
    let (version, digest) = catalog.install_fixture_package(package("antigravity"));
    let account = ProviderAccountId::try_from(ACCOUNT.to_owned()).unwrap();
    let ask = |preset: &str| {
        refuse(
            state,
            &parent,
            "antigravity",
            &account,
            preset,
            &version,
            &digest,
        )
    };
    assert_eq!(ask("gemini-neon-high"), Ok(()));

    let now = chrono::Utc::now().timestamp_millis();
    limit_gemini(state, now + 59 * MINUTE).await;
    assert_eq!(ask("gemini-neon-high"), Ok(()));

    let until = now + 90 * MINUTE;
    limit_gemini(state, until).await;
    let refused = ask("gemini-neon-high").unwrap_err();
    assert_eq!(refused["error"]["code"], "quota_held");
    assert_eq!(refused["error"]["admission"], "not_submitted");
    assert_eq!(refused["error"]["quota_group"], "gemini");
    assert_eq!(refused["error"]["until_ms"], until);
    assert_eq!(ask("no-such-preset"), Ok(()), "another check refuses it");
}
