//! Whether a socket of the runtime has news that no task saw yet. Its epoll
//! knows, and can be asked like any other file.
use tokio::runtime::Runtime;

#[derive(Default)]
pub(super) struct Unseen {
    #[cfg(target_os = "linux")]
    epoll: std::sync::OnceLock<std::os::fd::OwnedFd>,
}

#[cfg(not(target_os = "linux"))]
impl Unseen {
    pub(super) fn runtime(&self, build: impl Fn() -> Runtime) -> Runtime {
        build()
    }
    pub(super) fn any(&self) -> bool {
        false
    }
}

#[cfg(target_os = "linux")]
impl Unseen {
    /// Builds the runtime and finds its epoll, which it does not hand out.
    pub(super) fn runtime(&self, build: impl Fn() -> Runtime) -> Runtime {
        use rustix::process::{PidfdFlags, PidfdGetfdFlags, getpid, pidfd_getfd, pidfd_open};
        static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _one = ONE.lock().unwrap_or_else(|held| held.into_inner());
        loop {
            let before = epolls();
            let runtime = build();
            let mut new = epolls();
            new.retain(|fd| !before.contains(fd));
            // The runtime has two numbers for its one. More are of another thread
            // of this process, that built its own just now.
            if let [fd, _] = new[..] {
                let own = pidfd_open(getpid(), PidfdFlags::empty()).unwrap();
                let copy = pidfd_getfd(own, fd, PidfdGetfdFlags::empty()).unwrap();
                self.epoll.set(copy).expect("one runtime");
                return runtime;
            }
        }
    }
    pub(super) fn any(&self) -> bool {
        use rustix::event::{PollFd, PollFlags, Timespec, poll};
        let Some(epoll) = self.epoll.get() else {
            return false;
        };
        let now = Timespec::default();
        let mut asked = [PollFd::new(epoll, PollFlags::IN)];
        poll(&mut asked, Some(&now)).is_ok_and(|news| news > 0)
    }
}

#[cfg(target_os = "linux")]
fn epolls() -> Vec<i32> {
    let open = std::fs::read_dir("/proc/self/fd").unwrap().flatten();
    open.filter(|file| {
        std::fs::read_link(file.path()).is_ok_and(|to| to.as_os_str() == "anon_inode:[eventpoll]")
    })
    .filter_map(|file| file.file_name().to_str()?.parse().ok())
    .collect()
}
