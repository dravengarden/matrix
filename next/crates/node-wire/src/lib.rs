//! What goes between the main and a node. One message brings a state from one
//! number to a later one. It names its stores, each with its kind and its own
//! position, so that only the store itself knows what a position means. Today
//! there is one: the ledger, of the kind `sqlite`.
pub mod passing;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::io::Read;

pub const FORMAT: u32 = 1;
pub const LEDGER: &str = "ledger";
pub const SQLITE: &str = "sqlite";

/// Proves which node asks. Never a part of an answer.
pub const TOKEN: &str = "matrix-node";
/// The state a node has, on a request that it passes on.
pub const STATE: &str = "matrix-state";
/// On the answer to it: how many bytes are the answer. A message follows.
pub const ANSWER: &str = "matrix-answer";
/// On the answer to it: the request changed nothing.
pub const READ: &str = "matrix-read";

/// The device that asked the node, by its address on the overlay.
pub const DEVICE: &str = "matrix-device";

/// A read that both sides answer, see `check`.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Question {
    pub path: String,
    pub body: serde_json::Value,
}

/// What the main answers to it, and of which state.
#[derive(Debug, Serialize, Deserialize)]
pub struct Told {
    pub at: u64,
    pub order: u64,
    pub status: u16,
    pub digest: String,
}

/// What a node has.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Has {
    pub format: u32,
    pub order: u64,
    pub stores: Vec<Position>,
    /// The checksums of its rows, after the main said that it began anew.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rows: Option<String>,
    /// Sessions that a person ended at the node while the main was away. Each
    /// has one name for ever, so to say it twice ends nothing else.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Position {
    pub id: String,
    pub kind: String,
    pub at: u64,
    /// The copy is not at `at` yet: it has pages of several states.
    #[serde(default)]
    pub plain: bool,
}

impl Has {
    pub fn new(order: u64, at: u64) -> Self {
        Self {
            format: FORMAT,
            order,
            stores: vec![Position {
                id: LEDGER.into(),
                kind: SQLITE.into(),
                at,
                plain: false,
            }],
            rows: None,
            left: Vec::new(),
        }
    }
    pub fn ledger(&self) -> Option<&Position> {
        let one = self.stores.iter().find(|s| s.id == LEDGER)?;
        (self.format == FORMAT && one.kind == SQLITE).then_some(one)
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Head {
    pub format: u32,
    /// Which ledger it is. Another one begins when a restored one is released.
    pub mark: String,
    /// The state that a node has after this message.
    pub order: u64,
    /// It brings the rows that are new after this one.
    pub since: u64,
    pub rows: Rows,
    /// The sessions whose change this message brings, each with its number.
    pub changed: Vec<(String, u64)>,
    pub stores: Vec<Part>,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rows {
    /// So many bytes of them follow, packed.
    Here(u32),
    /// The main began anew. Say which ones are here.
    Compare,
    /// The main still collects them.
    Later,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Part {
    pub id: String,
    pub kind: String,
    pub what: What,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum What {
    Nothing,
    /// An increment of so many bytes.
    Here(u32),
    /// Too much for one message, or a position that the main does not know.
    Compare,
}

pub struct Message {
    pub head: Head,
    pub rows: Vec<u8>,
    pub ledger: Vec<u8>,
}

impl Message {
    pub fn ledger(&self) -> Result<&What> {
        let one = self.head.stores.iter().find(|s| s.id == LEDGER);
        let one = one.filter(|s| s.kind == SQLITE).context("no ledger")?;
        Ok(&one.what)
    }

    pub fn bytes(&self) -> Result<Vec<u8>> {
        let head = serde_json::to_vec(&self.head)?;
        let mut out = u32::try_from(head.len())?.to_le_bytes().to_vec();
        out.extend(head);
        out.extend(&self.rows);
        out.extend(&self.ledger);
        Ok(out)
    }

    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let (length, rest) = bytes.split_first_chunk().context("cut message")?;
        let (head, rest) = rest
            .split_at_checked(u32::from_le_bytes(*length) as usize)
            .context("cut message")?;
        // Names the format even when this release cannot read the others.
        #[derive(Deserialize)]
        struct Named {
            format: u32,
        }
        let named: Named = serde_json::from_slice(head)?;
        ensure!(named.format == FORMAT, "the main speaks another format");
        let head: Head = serde_json::from_slice(head)?;
        let size = match head.rows {
            Rows::Here(size) => size as usize,
            _ => 0,
        };
        let (rows, ledger) = rest.split_at_checked(size).context("cut message")?;
        let here = head.stores.iter().find(|s| s.id == LEDGER);
        let size = match here {
            Some(Part {
                what: What::Here(size),
                kind,
                ..
            }) if kind == SQLITE => *size as usize,
            _ => 0,
        };
        ensure!(ledger.len() == size, "cut message");
        Ok(Self {
            rows: rows.to_vec(),
            ledger: ledger.to_vec(),
            head,
        })
    }
}

/// A row by its name and bytes.
pub fn sum(key: &str, value: &[u8]) -> u64 {
    use sha2::{Digest, Sha256};
    let hash = Sha256::new()
        .chain_update(key.as_bytes())
        .chain_update([0])
        .chain_update(value)
        .finalize();
    u64::from_le_bytes(hash[..8].try_into().expect("8 bytes"))
}

pub type Row = (String, Option<String>);

/// With the places, in the list that a node sent, of rows that are gone.
#[derive(Default, Serialize, Deserialize)]
pub struct Packed {
    pub rows: Vec<Row>,
    #[serde(default)]
    pub gone: Vec<u32>,
}

const MOST: u64 = 64 << 20;

pub fn pack(value: &impl Serialize) -> Result<Vec<u8>> {
    Ok(zstd::bulk::compress(&serde_json::to_vec(value)?, 6)?)
}

pub fn open<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    let text = zstd::stream::read::Decoder::new(bytes)?.take(MOST);
    Ok(serde_json::from_reader(std::io::BufReader::new(text))?)
}

pub fn sums(all: impl Iterator<Item = u64>) -> String {
    use base64::{Engine, engine::general_purpose::STANDARD};
    STANDARD.encode(all.flat_map(u64::to_le_bytes).collect::<Vec<_>>())
}

pub fn unsums(text: &str) -> Result<Vec<u64>> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let bytes = STANDARD.decode(text)?;
    let (all, rest) = bytes.as_chunks();
    ensure!(rest.is_empty(), "cut list");
    Ok(all.iter().map(|one| u64::from_le_bytes(*one)).collect())
}
