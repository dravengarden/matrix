//! Where the selected translator's service is and how the Controller proves
//! itself there: one private file, written by the host's operator.
//!
//! The file is read for every request, so a new token or its removal takes
//! effect without a Controller restart.

use anyhow::{Context as _, Result, ensure};
use axum::http::{HeaderValue, Method, header};
use serde::Deserialize;
use std::io::Read as _;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

const MAX_FILE_BYTES: u64 = 4096;
const OWNER_HEADER: &str = "x-torres-owner";

/// The token goes to the configured address only: no redirect, no proxy.
static CLIENT: LazyLock<reqwest::Result<reqwest::Client>> = LazyLock::new(|| {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .connect_timeout(std::time::Duration::from_secs(5))
        .build()
});

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    address: SocketAddr,
    token: String,
}

pub struct Connection {
    client: &'static reqwest::Client,
    address: SocketAddr,
    authorization: HeaderValue,
}

/// `<data>/plugins/connections/<plugin id>.json`
pub fn path(plugins: &Path, plugin_id: &str) -> PathBuf {
    plugins
        .join("connections")
        .join(format!("{plugin_id}.json"))
}

/// The connection, or `None` without a usable file. A broken file is reported
/// without its content.
pub fn load(path: &Path) -> Option<Connection> {
    match read(path) {
        Ok(connection) => connection,
        Err(error) => {
            tracing::error!(error = %format!("{error:#}"), "document translator connection is unusable");
            None
        }
    }
}

pub(super) fn read(path: &Path) -> Result<Option<Connection>> {
    let missing = std::fs::symlink_metadata(path)
        .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound);
    if missing {
        return Ok(None);
    }
    let file = cowboy::local_operator::private_file(path, false)
        .context("the file must be regular, mode 0600 and owned by the Service account")?;
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_FILE_BYTES,
        "the file is too large"
    );
    let document: Document =
        cowboy::credentials::decode_private_json(&bytes, "document translator connection")?;
    ensure!(
        document.address.ip().is_loopback() && document.address.port() != 0,
        "the address must be loopback: the token travels over plain HTTP"
    );
    ensure!(
        (43..=128).contains(&document.token.len())
            && document
                .token
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')),
        "the token must be 43 to 128 letters, digits, '-' or '_'"
    );
    let mut authorization = HeaderValue::from_str(&format!("Bearer {}", document.token))
        .context("encoding the token")?;
    authorization.set_sensitive(true);
    Ok(Some(Connection {
        client: CLIENT.as_ref().context("building the HTTP client")?,
        address: document.address,
        authorization,
    }))
}

impl Connection {
    /// Start a request to `path` below the service's root on behalf of `owner`.
    pub fn request(&self, method: Method, path: &str, owner: &str) -> reqwest::RequestBuilder {
        self.client
            .request(method, format!("http://{}/{path}", self.address))
            .header(header::AUTHORIZATION, self.authorization.clone())
            .header(OWNER_HEADER, owner)
    }
}
