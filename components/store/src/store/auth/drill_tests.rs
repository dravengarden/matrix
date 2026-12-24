use std::os::unix::fs::{PermissionsExt as _, symlink};

use super::super::file::tests::{SECRET, marked_copy};
use super::super::file::{AuthFile, Place};
use super::*;
use crate::file_origin::Origins;

/// `live` has the Store in use, `copy` a private copy as a backup makes it.
struct Hosts {
    _root: tempfile::TempDir,
    root: PathBuf,
}

impl Hosts {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let hosts = Self {
            root: root.path().canonicalize().unwrap(),
            _root: root,
        };
        for dir in ["live", "live/home", "copy", "copy/home"] {
            let dir = hosts.root.join(dir);
            std::fs::create_dir(&dir).unwrap();
            set_mode(&dir, 0o700);
        }
        marked_copy(&hosts.main("live")).await;
        std::fs::copy(hosts.main("live"), hosts.main("copy")).unwrap();
        hosts
    }

    fn main(&self, of: &str) -> PathBuf {
        self.root.join(of).join("matrix.sqlite3")
    }

    async fn run(&self, main: &Path, home: &Path) -> Result<Vec<(&'static str, u64)>> {
        let live = [self.root.join("live"), self.root.join("not there")];
        move_a_copy(main, home, &live).await
    }

    /// It is refused for this reason, and no file is changed or created.
    async fn refused(&self, main: &Path, home: &Path, why: &str) {
        let before = self.files();
        let error = format!("{:#}", self.run(main, home).await.unwrap_err());
        assert!(error.contains(why), "{why}: {error}");
        assert!(!error.contains(SECRET), "{error}");
        assert_eq!(self.files(), before, "{why}");
    }

    fn files(&self) -> Vec<(PathBuf, Vec<u8>)> {
        let mut found = Vec::new();
        for of in ["live", "copy"] {
            for entry in std::fs::read_dir(self.root.join(of)).unwrap() {
                let path = entry.unwrap().path();
                let bytes = std::fs::read(&path).unwrap_or_default();
                found.push((path, bytes));
            }
        }
        found.sort();
        found
    }
}

fn set_mode(path: &Path, mode: u32) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

#[tokio::test]
async fn the_sign_ins_of_a_copy_move_as_at_a_start() {
    let hosts = Hosts::new().await;
    let (main, home) = (hosts.main("copy"), hosts.root.join("copy/home"));
    let live = hosts.main("live");
    let before = std::fs::read(&live).unwrap();
    let moved = hosts.run(&main, &home).await.unwrap();
    assert!(moved.contains(&("users", 2)) && moved.contains(&("user_sessions", 2)));
    assert!(!format!("{moved:?}").contains(SECRET));
    let origins = Origins::default();
    origins.locate(home.clone());
    origins.observe_main(&main);
    let file = AuthFile::beside(&main, &origins);
    assert_eq!(file.locate().unwrap(), Place::File { voided: None });
    assert_eq!(std::fs::read(live).unwrap(), before);
    // It is no fresh copy any more.
    let again = hosts.run(&main, &home).await.unwrap_err();
    assert!(again.to_string().contains("no mark of a backup"));
}

#[tokio::test]
async fn live_data_is_refused_under_every_name() {
    let hosts = Hosts::new().await;
    let (copy, home) = (hosts.main("copy"), hosts.root.join("copy/home"));
    let live = "keeps live data";
    // Even with a mark, so that only the place decides.
    hosts.refused(&hosts.main("live"), &home, live).await;
    hosts
        .refused(&copy, &hosts.root.join("live/home"), live)
        .await;
    symlink("live", hosts.root.join("alias")).unwrap();
    hosts.refused(&hosts.main("alias"), &home, live).await;
    hosts
        .refused(&copy, &hosts.root.join("alias/home"), live)
        .await;
    let dots = hosts.root.join("copy/../live/matrix.sqlite3");
    hosts.refused(&dots, &home, live).await;

    // The live directory can itself be named by a link.
    let named = [hosts.root.join("alias")];
    let error = move_a_copy(&hosts.main("live"), &home, &named).await;
    assert!(error.unwrap_err().to_string().contains(live));

    // The directory above.
    set_mode(&hosts.root, 0o700);
    std::fs::copy(&copy, hosts.root.join("matrix.sqlite3")).unwrap();
    let above = hosts.root.join("matrix.sqlite3");
    hosts.refused(&above, &home, "live data below it").await;
}

/// A bind mount has another path and the same inode, as this directory has when
/// the live one is known by a path that is no longer its own.
#[tokio::test]
async fn live_data_is_known_by_its_inode() {
    let hosts = Hosts::new().await;
    let known = std::fs::File::open(hosts.root.join("copy")).unwrap();
    use std::os::fd::AsRawFd as _;
    let other_name = PathBuf::from(format!("/proc/self/fd/{}/.", known.as_raw_fd()));
    let home = hosts.root.join("copy/home");
    let refused = move_a_copy(&hosts.main("copy"), &home, &[other_name]).await;
    assert!(refused.unwrap_err().to_string().contains("keeps live data"));
}

#[tokio::test]
async fn a_main_store_that_is_no_private_file_is_refused() {
    let hosts = Hosts::new().await;
    let (copy, home) = (hosts.main("copy"), hosts.root.join("copy/home"));
    let link = hosts.root.join("copy/link.sqlite3");
    symlink(hosts.main("live"), &link).unwrap();
    hosts.refused(&link, &home, "a link or no plain file").await;
    std::fs::remove_file(&link).unwrap();
    std::fs::hard_link(hosts.main("live"), &link).unwrap();
    hosts.refused(&link, &home, "another name").await;
    std::fs::remove_file(&link).unwrap();
    for path in [copy.clone(), hosts.root.join("copy"), home.clone()] {
        let mode = std::fs::metadata(&path).unwrap().mode();
        set_mode(&path, mode | 0o040);
        hosts.refused(&copy, &home, "not private").await;
        set_mode(&path, mode);
    }
    hosts
        .refused(&hosts.root.join("copy/none"), &home, "looking for")
        .await;
}

#[tokio::test]
async fn a_store_in_use_or_already_moved_is_refused() {
    let hosts = Hosts::new().await;
    let (copy, home) = (hosts.main("copy"), hosts.root.join("copy/home"));
    // As any Controller does, before it opens its Store.
    let plugins = PluginDir::open(copy.parent().unwrap()).unwrap();
    let controller = ControllerLock::acquire(&plugins).unwrap();
    hosts.refused(&copy, &home, "already in use").await;
    drop(controller);

    let file = hosts.root.join("copy/auth.sqlite3");
    std::fs::write(&file, "").unwrap();
    hosts.refused(&copy, &home, "an auth.sqlite3 already").await;
    std::fs::remove_file(file).unwrap();

    // A Controller has opened this one, or it was never a backup.
    let db = rusqlite::Connection::open(&copy).unwrap();
    db.execute_batch("PRAGMA application_id=0").unwrap();
    db.close().unwrap();
    hosts.refused(&copy, &home, "no mark of a backup").await;
}
