//! The stored form of a family's state: named, versioned and bounded.

use super::Rules;
use serde::{Deserialize, Serialize};

/// Size a whole session's state should stay under.
pub const TARGET_BYTES: usize = 8 * 1024;
/// Size no stored state may exceed. Text that can reach it goes to an object
/// and leaves a reference behind.
pub const MAX_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SnapshotError {
    TooLarge { bytes: usize },
    WrongFamily { found: String },
    UnknownVersion { found: u32 },
    Malformed(String),
}

impl std::fmt::Display for SnapshotError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooLarge { bytes } => {
                write!(f, "session rule state has {bytes} bytes, over {MAX_BYTES}")
            }
            Self::WrongFamily { found } => write!(f, "state belongs to rule family {found:?}"),
            Self::UnknownVersion { found } => write!(f, "unknown rule state version {found}"),
            Self::Malformed(reason) => write!(f, "malformed rule state: {reason}"),
        }
    }
}

impl std::error::Error for SnapshotError {}

#[derive(Serialize)]
struct Written<'a, S> {
    family: &'a str,
    version: u32,
    state: &'a S,
}

#[derive(Deserialize)]
struct Read {
    family: String,
    version: u32,
    state: serde_json::Value,
}

/// Encode a state, refusing one over [`MAX_BYTES`].
pub fn encode<R: Rules>(state: &R::State) -> Result<Vec<u8>, SnapshotError> {
    let bytes = serde_json::to_vec(&Written {
        family: R::FAMILY,
        version: R::VERSION,
        state,
    })
    .map_err(|error| SnapshotError::Malformed(error.to_string()))?;
    if bytes.len() > MAX_BYTES {
        return Err(SnapshotError::TooLarge { bytes: bytes.len() });
    }
    Ok(bytes)
}

/// Decode a state this version of the family wrote.
pub fn decode<R: Rules>(bytes: &[u8]) -> Result<R::State, SnapshotError> {
    if bytes.len() > MAX_BYTES {
        return Err(SnapshotError::TooLarge { bytes: bytes.len() });
    }
    let read: Read = serde_json::from_slice(bytes)
        .map_err(|error| SnapshotError::Malformed(error.to_string()))?;
    if read.family != R::FAMILY {
        return Err(SnapshotError::WrongFamily { found: read.family });
    }
    if read.version != R::VERSION {
        return Err(SnapshotError::UnknownVersion {
            found: read.version,
        });
    }
    serde_json::from_value(read.state).map_err(|error| SnapshotError::Malformed(error.to_string()))
}
