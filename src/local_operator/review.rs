//! Host authority for independent release reviews. No session setting can
//! select the repository, comparison base or signer transport identity.
use anyhow::{Result, ensure};
use std::{fs, os::unix::fs::MetadataExt};

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    pub remote: String,
    pub approved_base: String,
    pub controller_uid: u32,
    pub reader_uid: u32,
}

pub const HOST: &str = "/etc/matrix/review-record.toml";
pub const ROOT: &str = "/var/lib/matrix-reviews";
pub const RUN: &str = "/run/matrix-reviews";

pub fn policy() -> Result<Policy> {
    let p = host_policy()?;
    check_directory(RUN, p.controller_uid, 0o022)?;
    ensure!(
        p.controller_uid == super::uid(),
        "Controller identity required"
    );
    Ok(p)
}

pub fn host_policy() -> Result<Policy> {
    for path in ["/", "/etc", "/etc/matrix", HOST, "/var", "/var/lib", "/run"] {
        let m = fs::symlink_metadata(path)?;
        ensure!(
            m.uid() == 0 && !m.is_symlink() && m.mode() & 0o022 == 0,
            "unsafe review policy"
        );
    }
    let p: Policy = toml::from_str(&fs::read_to_string(HOST)?)?;
    ensure!(
        p.controller_uid != 0
            && p.reader_uid != 0
            && p.reader_uid != p.controller_uid
            && p.approved_base.len() == 40
            && p.approved_base
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            && p.remote.starts_with("https://")
            && !p.remote.contains(['@', '?', '#']),
        "invalid review policy"
    );
    check_directory(ROOT, p.controller_uid, 0o077)?;
    Ok(p)
}

fn check_directory(path: &str, owner: u32, mask: u32) -> Result<()> {
    let dir = fs::symlink_metadata(path)?;
    ensure!(
        dir.is_dir() && dir.uid() == owner && dir.mode() & mask == 0,
        "unsafe review directory"
    );
    Ok(())
}
