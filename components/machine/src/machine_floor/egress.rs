use super::*;
use std::{
    fs,
    io::Read,
    os::unix::fs::{FileTypeExt, OpenOptionsExt},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Profile {
    kind: String,
    launcher: String,
    proxy_socket: String,
    health_file: String,
    max_health_age_secs: u64,
}

#[derive(Deserialize)]
struct Health {
    checked_at_ms: Option<u64>,
    checked_at: Option<u64>,
    warp: String,
    loc: String,
    region: String,
}

impl Profile {
    pub(super) fn healthy(&self) -> bool {
        self.read_health().is_ok()
    }

    fn read_health(&self) -> Result<()> {
        ensure!(
            fs::metadata(&self.proxy_socket)?.file_type().is_socket(),
            "missing proxy socket"
        );
        // A failed publisher must never block the shared witness on a FIFO.
        let file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
            .open(&self.health_file)?;
        let meta = file.metadata()?;
        ensure!(meta.is_file() && meta.len() <= 8192, "invalid health file");
        let h: Health = serde_json::from_reader(file.take(8193))?;
        let checked = match (h.checked_at_ms, h.checked_at) {
            (Some(ms), None) => Duration::from_millis(ms),
            (None, Some(s)) => Duration::from_secs(s),
            (Some(ms), Some(s)) if (ms / 1000).abs_diff(s) <= 1 => Duration::from_millis(ms),
            _ => anyhow::bail!("invalid health timestamp"),
        };
        let now = SystemTime::now();
        let age = Duration::from_secs(self.max_health_age_secs);
        ensure!(
            h.warp == "on"
                && h.loc == "US"
                && h.region == "Oregon"
                && now.duration_since(meta.modified()?)? <= age
                && now.duration_since(UNIX_EPOCH.checked_add(checked).context("invalid epoch")?)?
                    <= age,
            "unhealthy egress"
        );
        Ok(())
    }
}

impl Policy {
    pub(super) fn validate_profiles(&self) -> Result<()> {
        for (name, p) in &self.egress_profiles {
            ensure!(
                !name.trim().is_empty()
                    && p.kind == "unix_http_netns_v1"
                    && p.max_health_age_secs > 0
                    && [&p.launcher, &p.proxy_socket, &p.health_file]
                        .iter()
                        .all(|path| Path::new(path).is_absolute() && !path.contains('\0')),
                "invalid egress profile"
            );
        }
        for (vendor, rule) in &self.vendor {
            if let Some(name) = &rule.egress_profile {
                ensure!(
                    *vendor == Vendor::Google && self.egress_profiles.contains_key(name),
                    "invalid vendor egress profile"
                );
            }
        }
        Ok(())
    }

    pub(super) fn profile(&self, v: Vendor) -> Option<&Profile> {
        self.egress_profiles
            .get(self.vendor.get(&v)?.egress_profile.as_ref()?)
    }
}

#[cfg(test)]
tokio::task_local!(static TEST_PROFILE: &'static Profile);

fn installed(id: &str) -> Option<&'static Profile> {
    let v = vendor(id)?;
    #[cfg(test)]
    if v == Vendor::Google
        && let Ok(p) = TEST_PROFILE.try_with(|p| *p)
    {
        return Some(p);
    }
    FLOOR.get()?.as_ref()?.policy.profile(v)
}

pub(crate) fn scoped(id: &str) -> bool {
    installed(id).is_some()
}

pub(super) fn google_authorized(ip: Ipv4Addr) -> Option<bool> {
    let policy = &FLOOR.get()?.as_ref()?.policy;
    policy.profile(Vendor::Google)?;
    Some(policy.allows(Vendor::Google, ip))
}

/// Insert immediately before the target, inside systemd's UnsetEnvironment
/// boundary and after any helper that reconstructs a closed environment.
pub(crate) fn egress_args(id: &str) -> Vec<String> {
    let Some(profile) = installed(id) else {
        return vec![];
    };
    vec![
        profile.launcher.clone(),
        "--proxy-socket".into(),
        profile.proxy_socket.clone(),
        "--".into(),
    ]
}

#[cfg(test)]
pub(crate) fn with_profile<T>(test: impl FnOnce() -> T) -> T {
    static PROFILE: OnceLock<Profile> = OnceLock::new();
    TEST_PROFILE.sync_scope(
        PROFILE.get_or_init(|| Profile {
            kind: "unix_http_netns_v1".into(),
            launcher: "/matrix-warp-enter".into(),
            proxy_socket: "/proxy.sock".into(),
            health_file: "/health.json".into(),
            max_health_age_secs: 180,
        }),
        test,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;
    fn source(dir: &Path) -> String {
        format!(
            r#"version = 1
enrollment_key_sha256 = "{}"
deny_vendors = []
[vendor.anthropic]
ipv4_egress = "192.0.2.42"
require_network = "ipv4_only_v1"
[vendor.google]
ipv4_egress = "192.0.2.42"
require_network = "ipv4_only_v1"
egress_profile = "warp"
[egress_profiles.warp]
kind = "unix_http_netns_v1"
launcher = "/matrix-warp-enter"
proxy_socket = "{}/proxy.sock"
health_file = "{}/health.json"
max_health_age_secs = 180
"#,
            "a".repeat(64),
            dir.display(),
            dir.display()
        )
    }

    #[test]
    fn scoped_egress_rejects_invalid_policy() {
        let text = source(Path::new("/run"));
        let parse = |s: &str| Policy::parse(s, &"a".repeat(64));
        assert!(parse(&text).is_ok());
        for (old, new) in [
            (
                "[vendor.anthropic]",
                "[vendor.anthropic]\negress_profile = \"warp\"",
            ),
            ("profiles.warp", "profiles.other"),
            ("unix_http_netns_v1", "socks"),
            ("/matrix-warp-enter", "relative"),
            ("/run/proxy", "proxy"),
            ("/run/health", "health"),
            ("180", "0"),
        ] {
            assert!(parse(&text.replace(old, new)).is_err(), "{old}");
        }
    }

    #[test]
    fn scoped_egress_health_only_gates_google() {
        let dir = tempfile::tempdir().unwrap();
        let p = Policy::parse(&source(dir.path()), &"a".repeat(64)).unwrap();
        let health = dir.path().join("health.json");
        let socket = dir.path().join("proxy.sock");
        let ip = "192.0.2.42".parse().unwrap();
        let check = |expected| {
            let a = p.authorization(ip);
            assert!(a.anthropic && p.allows(Vendor::Anthropic, ip));
            assert_eq!(a.google, expected);
            assert_eq!(p.allows(Vendor::Google, ip), expected);
        };
        let now = chrono::Utc::now().timestamp_millis();
        let good =
            serde_json::json!({"checked_at_ms":now,"warp":"on","loc":"US","region":"Oregon"});
        fs::write(&health, good.to_string()).unwrap();
        fs::write(&socket, "").unwrap();
        check(false);
        fs::remove_file(&socket).unwrap();
        let _listener = UnixListener::bind(&socket).unwrap();
        check(true);
        for (field, value) in [
            ("warp", "off".into()),
            ("loc", "CA".into()),
            ("region", "Ohio".into()),
            ("checked_at_ms", (now - 181000).into()),
            ("checked_at_ms", (now + 60000).into()),
        ] {
            let mut bad = good.clone();
            bad[field] = value;
            fs::write(&health, bad.to_string()).unwrap();
            check(false);
        }
        let mut both = good.clone();
        both["checked_at"] = (now / 1000).into();
        fs::write(&health, both.to_string()).unwrap();
        check(true);
        let mut mismatched = good.clone();
        mismatched["checked_at"] = ((now / 1000) - 5).into();
        fs::write(&health, mismatched.to_string()).unwrap();
        check(false);
        let mut seconds = good;
        seconds.as_object_mut().unwrap().remove("checked_at_ms");
        seconds["checked_at"] = (now / 1000).into();
        fs::write(&health, seconds.to_string()).unwrap();
        check(true);
        fs::File::open(&health)
            .unwrap()
            .set_modified(UNIX_EPOCH)
            .unwrap();
        check(false);
        fs::remove_file(health).unwrap();
        check(false);
    }
}
