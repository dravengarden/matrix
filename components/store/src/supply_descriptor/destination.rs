use anyhow::{Context, Result, ensure};
use std::net::{IpAddr, SocketAddr};
use url::Url;
pub fn canonical(host: &str) -> Result<String> {
    ensure!(!host.ends_with(".."), "invalid DNS name");
    let name = url::Host::parse(host.trim_end_matches('.'))?;
    let url::Host::Domain(name) = name else {
        anyhow::bail!("IP literal")
    };
    ensure!(
        name.len() <= 253
            && name.contains('.')
            && name.split('.').all(|s| !s.is_empty()
                && s.len() <= 63
                && !s.starts_with('-')
                && !s.ends_with('-')
                && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')),
        "invalid DNS name"
    );
    Ok(name)
}
fn ordinary(host: &str) -> Result<String> {
    let name = canonical(host)?;
    for reserved in [
        "anthropic.com",
        "claude.ai",
        "claude.com",
        "anthropic.ai",
        "google.com",
        "googleapis.com",
        "googleusercontent.com",
        "gstatic.com",
        "antigravity.dev",
        "openai.com",
        "chatgpt.com",
        "deepseek.com",
        "localhost",
        "internal",
        "local",
        "home.arpa",
        "gateway.ai.cloudflare.com",
    ] {
        ensure!(
            name != reserved && !name.ends_with(&format!(".{reserved}")),
            "reserved destination"
        );
    }
    Ok(name)
}
pub fn parse(raw: &str) -> Result<Url> {
    ensure!(
        raw.len() <= 1024
            && raw.starts_with("https://")
            && !raw.contains(['@', '%', '\\', '?', '#'])
            && !raw.chars().any(|c| c.is_whitespace() || c.is_control()),
        "ambiguous destination"
    );
    let rest = &raw[8..];
    ensure!(
        !rest.starts_with('/')
            && !rest.contains("//")
            && !rest.split('/').any(|p| matches!(p, "." | "..")),
        "ambiguous path"
    );
    let mut url = Url::parse(raw)?;
    ensure!(
        url.port_or_known_default() == Some(443)
            && url.username().is_empty()
            && url.password().is_none(),
        "invalid origin"
    );
    let host = ordinary(url.host_str().context("missing host")?)?;
    url.set_host(Some(&host))?;
    ensure!(
        url.path()
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/_-.".contains(&b)),
        "invalid path"
    );
    Ok(url)
}
fn public(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let [a, b, c, _] = v.octets();
            !matches!(a, 0 | 10 | 127 | 224..=255)
                && !matches!(
                    (a, b),
                    (100, 64..=127) | (169, 254) | (172, 16..=31) | (192, 168) | (198, 18..=19)
                )
                && !matches!(
                    (a, b, c),
                    (192, 0, 0 | 2) | (192, 88, 99) | (198, 51, 100) | (203, 0, 113)
                )
                && v.octets() != [168, 63, 129, 16]
        }
        IpAddr::V6(v) => {
            let [a, b, ..] = v.segments();
            (0x2000..=0x3fff).contains(&a)
                && !matches!(
                    (a, b),
                    (0x2001, 0..=0x1ff | 0xdb8) | (0x2002, _) | (0x3fff, 0..=0xfff)
                )
        }
    }
}
pub struct Resolution {
    pub aliases: Vec<String>,
    pub addresses: Vec<IpAddr>,
}
pub trait Resolver {
    /// Return the complete CNAME chain and both A and AAAA sets. A partial
    /// answer, timeout, cycle or unsupported record must return an error.
    fn resolve(&self, host: &str) -> Result<Resolution>;
}
pub fn pin(url: &Url, resolver: &impl Resolver) -> Result<SocketAddr> {
    let host = url.host_str().context("missing host")?;
    let answer = resolver.resolve(host)?;
    ensure!(answer.aliases.len() <= 16, "CNAME depth");
    let mut names = std::collections::HashSet::from([host.to_owned()]);
    for alias in answer.aliases {
        ensure!(names.insert(ordinary(&alias)?), "DNS loop");
    }
    ensure!(
        !answer.addresses.is_empty() && answer.addresses.iter().all(public),
        "private or incomplete DNS"
    );
    Ok(SocketAddr::new(answer.addresses[0], 443))
}
