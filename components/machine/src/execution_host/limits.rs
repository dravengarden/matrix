//! Workload limits: one descendant cgroup for everything the agent starts.
//!
//! The keeper moves itself (and so the executor it starts) into a `keeper`
//! leaf of its delegated unit and gives every start a tree beneath `work`,
//! which carries the limits. The workload therefore reaches its own limit
//! before the unit does, and an out-of-memory kill never picks the keeper.
//!
//! This protects the session from its own workload. It is not a security
//! boundary: the workload runs as the same user as the keeper.

use serde::{Deserialize, Serialize};

/// Memory the unit always keeps for the keeper and executor.
pub const RESERVE_MIB: u64 = 1024;
/// Tasks the unit always keeps for the keeper and executor.
const RESERVE_TASKS: u64 = 256;
pub const MIN_MEMORY_MIB: u64 = 1024;
pub const MIN_CPU_WEIGHT: u64 = 10;
pub const MIN_TASKS: u64 = 128;
#[cfg(target_os = "linux")]
const MIB: u64 = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    pub memory_mib: u64,
    pub cpu_weight: u64,
    pub tasks_max: u64,
}

impl Limits {
    /// Refuse a limit too small to run basic commands.
    ///
    /// # Errors
    /// Names the offending field.
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.memory_mib < MIN_MEMORY_MIB {
            return Err("resources.memory_mib is below 1024");
        }
        if !(MIN_CPU_WEIGHT..=10_000).contains(&self.cpu_weight) {
            return Err("resources.cpu_weight is outside 10..=10000");
        }
        if self.tasks_max < MIN_TASKS {
            return Err("resources.tasks_max is below 128");
        }
        Ok(())
    }

    /// These limits inside a unit that allows `memory_mib` and `tasks`
    /// (`None` is unlimited); `None` when the unit has no room for the
    /// reserve and a usable workload.
    #[must_use]
    pub fn within(self, unit_memory_mib: Option<u64>, unit_tasks: Option<u64>) -> Option<Self> {
        let room = |limit: Option<u64>, reserve: u64| {
            limit.map_or(u64::MAX, |limit| limit.saturating_sub(reserve))
        };
        let limits = Self {
            memory_mib: self.memory_mib.min(room(unit_memory_mib, RESERVE_MIB)),
            tasks_max: self.tasks_max.min(room(unit_tasks, RESERVE_TASKS)),
            ..self
        };
        limits.validate().is_ok().then_some(limits)
    }
}

/// What an agent is told about a kernel out-of-memory kill in its command.
#[must_use]
pub(super) fn out_of_memory(
    kills: u64,
    limit_mib: u64,
    peak_mib: Option<u64>,
) -> Option<serde_json::Value> {
    (kills > 0).then(|| {
        let peak = peak_mib.map_or_else(String::new, |peak| format!(" (session peak {peak} MiB)"));
        serde_json::json!({
            "code": "workload_out_of_memory",
            "what": format!("The kernel killed {kills} process(es) of this command for lack of memory."),
            "why": format!("All commands of this session share {limit_mib} MiB{peak}."),
            "fix": "Lower parallelism or stop other running commands, then retry.",
            "needs_approval": "Raising the project's memory limit needs the owner.",
        })
    })
}

#[cfg(target_os = "linux")]
pub(super) use linux::Workload;

#[cfg(target_os = "linux")]
mod linux {
    use std::io::{Error, Result};
    use std::path::{Path, PathBuf};

    use super::{Limits, MIB};

    /// The limited cgroup that holds the session's process trees.
    pub(in crate::execution_host) struct Workload {
        pub(in crate::execution_host) path: PathBuf,
        /// Holds starts that get no process tree of their own.
        pub(in crate::execution_host) shared: PathBuf,
        pub(in crate::execution_host) limits: Limits,
    }

    /// This process's own non-root cgroup v2 directory.
    pub(in crate::execution_host) fn own_cgroup() -> Option<PathBuf> {
        let content = std::fs::read_to_string("/proc/self/cgroup").ok()?;
        let relative = content
            .lines()
            .find_map(|line| line.strip_prefix("0::"))?
            .trim_matches('/');
        // The root cgroup is the whole host, never a keeper's scope.
        (!relative.is_empty()).then(|| Path::new("/sys/fs/cgroup").join(relative))
    }

    /// A cgroup limit file: `None` for `max`.
    fn limit(path: &Path, file: &str) -> Result<Option<u64>> {
        let text = std::fs::read_to_string(path.join(file))?;
        match text.trim() {
            "max" => Ok(None),
            value => value.parse().map(Some).map_err(Error::other),
        }
    }

    impl Workload {
        /// Split this process's delegated cgroup into a `keeper` leaf, which
        /// it joins, and a limited `work` sibling. Call before starting any
        /// child. A failure leaves the process running with only the unit's
        /// own limit.
        pub(in crate::execution_host) fn establish(requested: Limits) -> Result<Self> {
            let unit = own_cgroup().ok_or_else(|| Error::other("no delegated cgroup"))?;
            let limits = requested
                .within(
                    limit(&unit, "memory.max")?.map(|bytes| bytes / MIB),
                    limit(&unit, "pids.max")?,
                )
                .ok_or_else(|| Error::other("the unit limit leaves no room for a workload"))?;
            let keeper = unit.join("keeper");
            let path = unit.join("work");
            std::fs::create_dir(&keeper)?;
            let result = (|| {
                std::fs::write(keeper.join("cgroup.procs"), "0")?;
                std::fs::write(unit.join("cgroup.subtree_control"), "+memory +pids +cpu")?;
                std::fs::create_dir(&path)?;
                std::fs::write(
                    path.join("memory.max"),
                    (limits.memory_mib * MIB).to_string(),
                )?;
                std::fs::write(path.join("pids.max"), limits.tasks_max.to_string())?;
                std::fs::write(path.join("cpu.weight"), limits.cpu_weight.to_string())?;
                // Each tree then reports its own out-of-memory kills.
                std::fs::write(path.join("cgroup.subtree_control"), "+memory")?;
                std::fs::create_dir(path.join("shared"))
            })();
            if let Err(error) = result {
                // Without controllers the unit holds processes itself again,
                // so trees keep working exactly as without limits.
                let _ = std::fs::remove_dir(path.join("shared"));
                let _ = std::fs::remove_dir(&path);
                let _ = std::fs::write(unit.join("cgroup.subtree_control"), "-memory -pids -cpu");
                let _ = std::fs::write(unit.join("cgroup.procs"), "0");
                let _ = std::fs::remove_dir(&keeper);
                return Err(error);
            }
            Ok(Self {
                shared: path.join("shared"),
                path,
                limits,
            })
        }

        pub(in crate::execution_host) fn peak_mib(&self) -> Option<u64> {
            limit(&self.path, "memory.peak")
                .ok()
                .flatten()
                .map(|bytes| bytes / MIB)
        }

        /// Kills in the whole workload since the keeper started.
        pub(in crate::execution_host) fn kills(&self) -> u64 {
            std::fs::read_to_string(self.path.join("memory.events"))
                .map_or(0, |events| oom_kills(&events))
        }
    }

    /// The kernel's count of processes killed for lack of memory.
    pub(in crate::execution_host) fn oom_kills(events: &str) -> u64 {
        events
            .lines()
            .find_map(|line| line.strip_prefix("oom_kill "))
            .and_then(|count| count.trim().parse().ok())
            .unwrap_or(0)
    }
}

#[cfg(target_os = "linux")]
pub(super) use linux::{oom_kills, own_cgroup};

#[cfg(test)]
mod tests {
    use super::*;

    const REQUEST: Limits = Limits {
        memory_mib: 24 * 1024,
        cpu_weight: 100,
        tasks_max: 32_768,
    };

    #[test]
    fn workload_limit_always_leaves_the_reserve() {
        let fit = |unit| {
            REQUEST
                .within(Some(unit), Some(115_022))
                .unwrap()
                .memory_mib
        };
        assert_eq!(fit(24 * 1024), 23 * 1024);
        assert_eq!(fit(20 * 1024), 19 * 1024);
        assert_eq!(fit(64 * 1024), 24 * 1024);
        assert_eq!(REQUEST.within(None, None), Some(REQUEST));
        assert_eq!(REQUEST.within(None, Some(1256)).unwrap().tasks_max, 1000);
        // No room for both: the caller keeps the unit's limit instead.
        assert_eq!(REQUEST.within(Some(1500), None), None);
        assert_eq!(REQUEST.within(None, Some(300)), None);
    }

    #[test]
    fn hostile_minimums_are_refused() {
        REQUEST.validate().unwrap();
        for limits in [
            Limits {
                memory_mib: 1023,
                ..REQUEST
            },
            Limits {
                cpu_weight: 9,
                ..REQUEST
            },
            Limits {
                cpu_weight: 10_001,
                ..REQUEST
            },
            Limits {
                tasks_max: 127,
                ..REQUEST
            },
        ] {
            assert!(limits.validate().is_err());
        }
    }

    #[test]
    fn only_kernel_evidence_reports_an_out_of_memory_kill() {
        assert_eq!(out_of_memory(0, 1024, Some(1024)), None);
        let event = out_of_memory(2, 1024, Some(1020)).unwrap();
        for key in ["code", "what", "why", "fix", "needs_approval"] {
            assert!(event[key].is_string(), "{key}");
        }
        assert!(event["why"].as_str().unwrap().contains("1024 MiB"));
        #[cfg(target_os = "linux")]
        {
            assert_eq!(
                oom_kills("low 0\nmax 9\noom 1\noom_kill 3\noom_group_kill 0\n"),
                3
            );
            assert_eq!(oom_kills("max 9\n"), 0);
        }
    }

    /// The keeper side, inside a unit of its own (see the test below).
    #[cfg(target_os = "linux")]
    #[test]
    fn limited_keeper_fixture() {
        use crate::execution_host::process_tree::{Trees, fixture};
        if std::env::var_os("MATRIX_LIMITS_FIXTURE").is_none() {
            return;
        }
        let workload = Workload::establish(Limits {
            memory_mib: 1024,
            ..REQUEST
        })
        .unwrap();
        let mut trees = Trees::within(&workload);
        let hungry = trees.admit_start("hungry", 1).unwrap();
        let calm = trees.admit_start("calm", 2).unwrap();
        trees.replied(1, true);
        trees.replied(2, true);
        let mut neighbour = fixture::run_in(&calm, "exec sleep 300");
        // Without a tree of its own, a start still runs inside the limit.
        let mut shared = fixture::run_in(&workload.shared.join("cgroup.procs"), "exec sleep 300");
        // `tail` holds its whole input while looking for a line end.
        let mut shell = fixture::run_in(&hungry, "head -c 3G /dev/zero | tail -n 1 | wc -c");
        shell.wait().unwrap();
        assert!(trees.out_of_memory("hungry") > 0);
        assert_eq!(trees.out_of_memory("calm"), 0);
        assert!(workload.kills() > 0);
        assert!(workload.peak_mib().unwrap() <= 1024);
        assert!(neighbour.try_wait().unwrap().is_none());
        // The evidence outlives the tree.
        trees.closed("hungry");
        trees.reap(None);
        assert!(trees.out_of_memory("hungry") > 0);
        trees.kill_all();
        let _ = neighbour.wait();
        trees.reap(None);
        let _ = shared.wait();
        assert_eq!(trees.reap(None), 0);
        println!("keeper survived");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn exhausting_the_workload_never_stops_the_keeper() {
        let output = std::process::Command::new("systemd-run")
            .args([
                "--user",
                "--quiet",
                "--pipe",
                "--wait",
                "--collect",
                "--property=Delegate=yes",
                "--property=OOMPolicy=continue",
                "--property=MemoryMax=2304M",
                "--property=MemorySwapMax=0",
                "--setenv=MATRIX_LIMITS_FIXTURE=1",
                &format!("--setenv=PATH={}", std::env::var("PATH").unwrap()),
            ])
            .arg(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "--nocapture",
                "execution_host::limits::tests::limited_keeper_fixture",
            ])
            .output();
        let Ok(output) = output else {
            eprintln!("no systemd-run; workload limits are not exercised here");
            return;
        };
        let text = String::from_utf8_lossy(&output.stdout);
        let errors = String::from_utf8_lossy(&output.stderr);
        if errors.contains("Failed to connect") {
            eprintln!("no user manager; workload limits are not exercised here");
            return;
        }
        assert!(
            output.status.success() && text.contains("keeper survived"),
            "{text}\n{errors}"
        );
    }
}
