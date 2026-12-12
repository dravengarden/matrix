//! Device settings of the Machine browser (`browser.*`), read at every open.
//! Running units keep the properties they were started with.
//! Both browser network settings are read once at Machine startup.

use std::time::Duration;

use crate::config::{Config, Handle, Scope, schema};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    pub max_instances: u32,
    /// Upper bound of an open's admitted budget (the unit's `MemoryMax`).
    pub memory_initial: u64,
    pub session_reserve: u64,
    pub memory_max: u64,
    /// Upper bound of the unit's `MemoryHigh`.
    pub memory_high: u64,
    /// Smallest budget an open is admitted with: about the expected
    /// resident working set.
    pub memory_reserve: u64,
    pub cpu_quota_percent: u32,
    pub tasks_max: u32,
    pub hibernate_after: Duration,
    pub max_runtime: Duration,
    pub profile_max_bytes: u64,
    pub instance_max_bytes: u64,
    pub snapshot_interval: Duration,
    pub staging_max_bytes: u64,
    pub max_width: u32,
    pub max_height: u32,
    pub disk_low_watermark: u64,
    /// Every unit runs IPv4-only, whatever an open requests.
    pub ipv4_only: bool,
    pub ipv4_per_unit: bool,
}

/// The kernel represents cgroup memory limits in whole native pages.
/// Round down so neither the ledger nor systemd exceeds a configured cap.
#[allow(unsafe_code)]
fn page_bytes() -> u64 {
    // SAFETY: sysconf reads a process-independent constant with no pointers.
    let size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    u64::try_from(size)
        .ok()
        .filter(|size| *size > 0)
        .expect("native page size")
}

impl Settings {
    #[must_use]
    pub fn from_config(handle: Option<&Handle>) -> Self {
        let config = handle.map_or_else(
            || std::sync::Arc::new(Config::defaults(Scope::Device)),
            Handle::current,
        );
        let page = page_bytes();
        let aligned = |bytes: u64| bytes - bytes % page;
        let integer =
            |key: &crate::config::Key<i64>| u32::try_from(config.get(key)).unwrap_or(u32::MAX);
        Self {
            max_instances: integer(&schema::DEVICE_BROWSER_MAX_INSTANCES),
            memory_initial: aligned(match config.get(&schema::DEVICE_BROWSER_MEMORY_INITIAL) {
                0 => config.get(&schema::DEVICE_BROWSER_MEMORY_MAX),
                bytes => bytes,
            }),
            session_reserve: config.get(&schema::DEVICE_BROWSER_SESSION_RESERVE),
            memory_max: aligned(config.get(&schema::DEVICE_BROWSER_MEMORY_MAX)),
            memory_high: aligned(config.get(&schema::DEVICE_BROWSER_MEMORY_HIGH)),
            memory_reserve: aligned(config.get(&schema::DEVICE_BROWSER_MEMORY_RESERVE)),
            cpu_quota_percent: integer(&schema::DEVICE_BROWSER_CPU_QUOTA),
            tasks_max: integer(&schema::DEVICE_BROWSER_TASKS_MAX),
            hibernate_after: config.get(&schema::DEVICE_BROWSER_HIBERNATE_AFTER),
            max_runtime: config.get(&schema::DEVICE_BROWSER_MAX_RUNTIME),
            profile_max_bytes: config.get(&schema::DEVICE_BROWSER_PROFILE_MAX_BYTES),
            instance_max_bytes: config.get(&schema::DEVICE_BROWSER_INSTANCE_MAX_BYTES),
            snapshot_interval: config.get(&schema::DEVICE_BROWSER_SNAPSHOT_INTERVAL),
            staging_max_bytes: config.get(&schema::DEVICE_BROWSER_STAGING_MAX_BYTES),
            max_width: integer(&schema::DEVICE_BROWSER_MAX_WIDTH),
            max_height: integer(&schema::DEVICE_BROWSER_MAX_HEIGHT),
            disk_low_watermark: config.get(&schema::DEVICE_DISK_LOW_WATERMARK),
            ipv4_per_unit: config.get(&schema::DEVICE_BROWSER_IPV4_PER_UNIT),
            ipv4_only: config.get(&schema::DEVICE_BROWSER_IPV4_ONLY),
        }
    }

    /// Whether a requested framebuffer fits this Device's bound and the
    /// protocol minimum.
    #[must_use]
    pub fn geometry_allowed(&self, width: u32, height: u32) -> bool {
        use crate::machine_protocol::machine_browser::{MIN_HEIGHT, MIN_WIDTH};
        (MIN_WIDTH..=self.max_width).contains(&width)
            && (MIN_HEIGHT..=self.max_height).contains(&height)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fractional_budget_matches_the_ledger_launch_and_cgroup() {
        static LEDGER: crate::launch_ledger::Ledger = crate::launch_ledger::Ledger::new();
        for key in ["memory_initial", "memory_max"] {
            let text = format!("schema = 1\n[browser]\n{key} = \"1.6GiB\"\n");
            let config = crate::config::check_text(Scope::Device, &text, None)
                .config
                .unwrap();
            let settings = Settings::from_config(Some(&Handle::new(config)));
            let raw = crate::config::parse_bytes("1.6GiB").unwrap();
            let expected = raw - raw % page_bytes();
            let budget = LEDGER
                .try_reserve(
                    settings.memory_reserve,
                    settings.memory_initial,
                    settings.session_reserve,
                    || Some(8 << 30),
                )
                .unwrap();
            assert_eq!(budget.bytes(), expected);
            assert_eq!(LEDGER.reserved_bytes(), expected);
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join("memory.max"), expected.to_string()).unwrap();
            super::super::unit::verify_budget(Some(dir.path()), budget.bytes()).unwrap();
        }
    }

    #[test]
    fn defaults_match_the_design_table() {
        let settings = Settings::from_config(None);
        assert_eq!(settings.max_instances, 1);
        assert_eq!(settings.memory_max, 2 << 30);
        assert_eq!(settings.memory_high, 1536 << 20);
        assert_eq!(settings.memory_initial, settings.memory_max);
        assert_eq!(settings.memory_reserve, 768 << 20);
        assert!(settings.memory_reserve <= settings.memory_high);
        assert!(settings.memory_high <= settings.memory_max);
        assert_eq!(settings.cpu_quota_percent, 200);
        assert_eq!(settings.tasks_max, 512);
        assert_eq!(settings.hibernate_after, Duration::from_secs(120));
        assert_eq!(settings.max_runtime, Duration::from_secs(30 * 60));
        assert_eq!(settings.profile_max_bytes, 256 << 20);
        assert_eq!(settings.instance_max_bytes, 128 << 20);
        assert_eq!(settings.snapshot_interval, Duration::from_secs(600));
        assert_eq!(settings.staging_max_bytes, 1 << 30);
        assert!(settings.geometry_allowed(2560, 1600));
        assert!(!settings.geometry_allowed(2561, 1600));
        assert!(!settings.geometry_allowed(319, 800));
        assert!(!settings.ipv4_only);
        assert!(!settings.ipv4_per_unit);
    }
}
