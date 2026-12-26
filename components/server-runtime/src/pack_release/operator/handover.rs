//! The Controller and signer share a host. This catches mistakes, but cannot
//! defend against a malicious agent with privileged shell access.
use super::*;
use crate::{
    local_operator::review::{RUN, host_policy},
    view_review::Review,
};
use std::{
    io::Write,
    os::unix::{
        fs::{FileTypeExt, MetadataExt},
        net::UnixStream,
    },
    time::Duration,
};

pub(super) struct Lease {
    pub review: Review,
    peer: UnixStream,
    started: std::time::Instant,
}

impl Lease {
    pub fn connect(_: &Path, commit: &str) -> Result<Self> {
        let policy = host_policy()?;
        ensure!(
            crate::local_operator::uid() == policy.reader_uid,
            "unexpected signer identity"
        );
        let dir = Path::new(RUN);
        let m = fs::symlink_metadata(dir)?;
        ensure!(
            m.is_dir() && m.uid() == policy.controller_uid && m.mode() & 0o022 == 0,
            "untrusted socket directory"
        );
        let path = dir.join("record.sock");
        let socket = fs::symlink_metadata(&path)?;
        ensure!(
            socket.file_type().is_socket() && socket.uid() == policy.controller_uid,
            "untrusted Controller socket"
        );
        Self::request(UnixStream::connect(path)?, commit)
    }

    pub fn request(mut peer: UnixStream, commit: &str) -> Result<Self> {
        let started = std::time::Instant::now();
        let timeout = Some(Duration::from_secs(5));
        peer.set_read_timeout(timeout)?;
        peer.set_write_timeout(timeout)?;
        peer.write_all(format!("{commit}!").as_bytes())?;
        let mut header = [0; 4];
        peer.read_exact(&mut header)?;
        let len = u32::from_be_bytes(header) as usize;
        ensure!(len <= 12 * 1024 * 1024, "oversized review");
        let mut buf = vec![0; len];
        peer.read_exact(&mut buf)?;
        let review = serde_json::from_slice(&buf)?;
        Ok(Self {
            review,
            peer,
            started,
        })
    }

    pub fn authorize(mut self, number: u64, digest: [u8; 32]) -> Result<()> {
        ensure!(number > 0, "missing release number");
        self.peer.write_all(&number.to_be_bytes())?;
        self.peer.write_all(&digest)?;
        let mut ack = [0; 32];
        self.peer.read_exact(&mut ack)?;
        ensure!(
            self.started.elapsed() < Duration::from_secs(5) && ack == digest,
            "issuance was not acknowledged"
        );
        Ok(())
    }

    pub fn finish(mut self) -> Result<Review> {
        let number = 0u64;
        self.peer.write_all(&number.to_be_bytes())?;
        let mut ack = [0; 2];
        self.peer.read_exact(&mut ack)?;
        ensure!(ack == *b"ok", "review acknowledgement missing");
        Ok(self.review)
    }
}

#[cfg(test)]
#[test]
fn signer_review_4_late_acknowledgement_is_not_authority() -> Result<()> {
    let (peer, mut controller) = UnixStream::pair()?;
    let review = serde_json::from_value(super::signer::tests::approval())?;
    let lease = Lease {
        review,
        peer,
        started: std::time::Instant::now() - Duration::from_secs(6),
    };
    controller.write_all(&[1; 32])?;
    assert!(lease.authorize(1, [1; 32]).is_err());
    Ok(())
}
