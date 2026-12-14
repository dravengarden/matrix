use anyhow::{Context, Result, ensure};
use std::{fs, path::Path};

fn isolated(root: &Path, local: &str, host: &str) -> Result<()> {
    let path = root.to_str().context("invalid mount path")?;
    let fields = local
        .lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>())
        .collect::<Vec<_>>();
    let mount = fields
        .iter()
        .find(|m| m.get(4) == Some(&path))
        .context("dedicated controller filesystem required")?;
    let dev = mount[2];
    ensure!(
        mount[3] == "/"
            && !mount
                .iter()
                .any(|s| s.starts_with("shared:") || s.starts_with("master:"))
            && fields.iter().filter(|m| m.get(2) == Some(&dev)).count() == 1
            && !fields.iter().any(|m| m
                .get(4)
                .is_some_and(|p| *p != path && Path::new(p).starts_with(root)))
            && !host.trim().is_empty()
            && !host
                .lines()
                .any(|l| l.split_whitespace().nth(2) == Some(dev)),
        "exposed or aliased controller filesystem"
    );
    Ok(())
}
pub(super) fn verify(root: &Path) -> Result<()> {
    ensure!(
        root.is_absolute() && root.canonicalize()? == root && root.parent().is_some(),
        "invalid controller mount"
    );
    for path in [
        std::env::current_dir()?,
        std::env::temp_dir(),
        std::path::PathBuf::from("/home"),
        "/srv/storage".into(),
    ] {
        ensure!(
            !path.starts_with(root) && !root.starts_with(path),
            "workspace overlap"
        );
    }
    ensure!(
        fs::read_link("/proc/self/ns/mnt")? != fs::read_link("/proc/1/ns/mnt")?,
        "shared host namespace"
    );
    isolated(
        root,
        &fs::read_to_string("/proc/self/mountinfo")?,
        &fs::read_to_string("/proc/1/mountinfo")?,
    )?;
    // A same-uid peer outside this namespace must not see even the mount
    // point through the host root. Inaccessible evidence is not proof.
    let outside = Path::new("/proc/1/root").join(root.strip_prefix("/")?);
    ensure!(
        !outside.try_exists()?,
        "controller path visible outside namespace"
    );
    Ok(())
}
#[test]
fn reject_direct_host_paths_and_bind_sources() {
    let root = Path::new("/private");
    let local = "7 2 8:3 / /private rw - ext4 /dev/x rw";
    let host = "8 1 8:2 / / rw - ext4 /dev/y rw";
    assert!(isolated(root, local, host).is_ok());
    assert!(isolated(root, local, local).is_err());
    assert!(isolated(root, local, &local.replace("/private", "/workspace")).is_err());
    assert!(isolated(root, &local.replace(" / ", " /work "), host).is_err());
    assert!(isolated(root, local, "").is_err());
}
