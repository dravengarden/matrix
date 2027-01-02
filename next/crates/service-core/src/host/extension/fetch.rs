//! Gets one file from a public https address for a session. An agent chose the
//! address, so nothing inside our networks may answer: every address of a name
//! is checked, and the connection goes to exactly the checked ones.
use std::{
    future::Future,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    time::Duration,
};

pub(super) const MAX_BYTES: usize = 2 * 1024 * 1024;
const REDIRECTS: usize = 3;
const CONNECT: Duration = Duration::from_secs(10);
const WHOLE: Duration = Duration::from_secs(30);
const PORT: u16 = 443;

pub(super) type Refused = (&'static str, &'static str);
const ADDRESS: Refused = (
    "invalid_argument",
    "url must be a plain https address on port 443, without a user or a password",
);
const INTERNAL: Refused = ("address_not_public", "the address is not a public one");
const FAILED: Refused = ("download_failed", "the file could not be downloaded");
const LARGE: Refused = ("too_large", "an extension has at most 2 MiB");
const SLOW: Refused = ("download_failed", "the download took too long");
const ROUND: Refused = ("download_failed", "the address redirects too often");

pub(super) enum Reply {
    File(Vec<u8>),
    /// Where to ask instead, as the server wrote it.
    Moved(String),
}

/// Names and connections. A test has its own.
pub(super) trait Net {
    fn lookup(&self, host: &str) -> impl Future<Output = Option<Vec<IpAddr>>> + Send;
    /// Connects to one of `to` and to nothing else.
    fn get(
        &self,
        url: &reqwest::Url,
        to: &[SocketAddr],
    ) -> impl Future<Output = Result<Reply, Refused>> + Send;
}

/// Whether the address is one of the public internet. What is not known to be
/// one is not.
fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => public_v4(ip),
        IpAddr::V6(ip) => public_v6(ip),
    }
}

fn public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !matches!(
        (a, b, c),
        (0 | 10 | 127 | 224..=255, _, _)
            // The tailnet lies here.
            | (100, 64..=127, _)
            | (169, 254, _)
            | (172, 16..=31, _)
            | (192, 168, _)
            | (192, 0, 0 | 2)
            | (192, 88, 99)
            | (198, 18 | 19, _)
            | (198, 51, 100)
            | (203, 0, 113)
    )
}

/// Only global unicast, without the ranges that carry another address inside.
fn public_v6(ip: Ipv6Addr) -> bool {
    let [a, b, ..] = ip.segments();
    a & 0xe000 == 0x2000
        && !(a == 0x2001 && (b < 0x0200 || b == 0x0db8))
        && a != 0x2002
        && !(a == 0x3fff && b < 0x1000)
}

pub(super) fn address(text: &str) -> Result<reqwest::Url, Refused> {
    let url = reqwest::Url::parse(text).map_err(|_| ADDRESS)?;
    let plain = url.scheme() == "https"
        && url.port_or_known_default() == Some(PORT)
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
        && url.host_str().is_some_and(|host| !host.is_empty())
        && url.as_str().len() <= 2048;
    plain.then_some(url).ok_or(ADDRESS)
}

/// The file, and the address that gave it after every redirect.
pub(super) async fn file(net: &impl Net, text: &str) -> Result<(Vec<u8>, reqwest::Url), Refused> {
    tokio::time::timeout(WHOLE, follow(net, address(text)?))
        .await
        .map_err(|_| SLOW)?
}

async fn follow(net: &impl Net, mut url: reqwest::Url) -> Result<(Vec<u8>, reqwest::Url), Refused> {
    for _ in 0..=REDIRECTS {
        let host = url.host_str().ok_or(ADDRESS)?;
        let literal = host.trim_start_matches('[').trim_end_matches(']');
        let all = match literal.parse::<IpAddr>() {
            Ok(ip) => vec![ip],
            Err(_) => net.lookup(host).await.ok_or(FAILED)?,
        };
        if all.is_empty() {
            return Err(FAILED);
        }
        if !all.iter().all(|ip| public(*ip)) {
            return Err(INTERNAL);
        }
        let to: Vec<_> = all
            .into_iter()
            .map(|ip| SocketAddr::new(ip, PORT))
            .collect();
        match net.get(&url, &to).await? {
            Reply::File(bytes) => return Ok((bytes, url)),
            Reply::Moved(next) => {
                url = address(url.join(&next).map_err(|_| ADDRESS)?.as_str())?;
            }
        }
    }
    Err(ROUND)
}

pub(super) struct Web;

impl Net for Web {
    async fn lookup(&self, host: &str) -> Option<Vec<IpAddr>> {
        let found = tokio::time::timeout(CONNECT, tokio::net::lookup_host((host, PORT)))
            .await
            .ok()?
            .ok()?;
        Some(found.map(|at| at.ip()).collect())
    }

    async fn get(&self, url: &reqwest::Url, to: &[SocketAddr]) -> Result<Reply, Refused> {
        // One client for one connection: no cookie, no name and no connection
        // of an earlier request is used again.
        let client = reqwest::Client::builder()
            .no_proxy()
            .https_only(true)
            .http1_only()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .referer(false)
            .connect_timeout(CONNECT)
            .pool_max_idle_per_host(0)
            .resolve_to_addrs(url.host_str().ok_or(ADDRESS)?, to)
            .build()
            .map_err(|_| FAILED)?;
        let mut reply = client
            .get(url.clone())
            .header("accept-encoding", "identity")
            .header("accept", "application/json, */*")
            .send()
            .await
            .map_err(|_| FAILED)?;
        if !reply.remote_addr().is_some_and(|at| to.contains(&at)) {
            return Err(INTERNAL);
        }
        if matches!(reply.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
            let next = reply.headers().get("location");
            let next = next.and_then(|to| to.to_str().ok()).ok_or(FAILED)?;
            return Ok(Reply::Moved(next.into()));
        }
        let packed = reply.headers().get("content-encoding");
        if reply.status() != reqwest::StatusCode::OK
            || packed.is_some_and(|how| how.as_bytes() != b"identity")
        {
            return Err(FAILED);
        }
        if reply.content_length().is_some_and(|n| n > MAX_BYTES as u64) {
            return Err(LARGE);
        }
        let mut bytes = Vec::new();
        while let Some(part) = reply.chunk().await.map_err(|_| FAILED)? {
            if bytes.len() + part.len() > MAX_BYTES {
                return Err(LARGE);
            }
            bytes.extend_from_slice(&part);
        }
        Ok(Reply::File(bytes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::VecDeque, sync::Mutex};

    /// Each name has its answers in order, and each request its reply.
    struct Fake {
        names: Mutex<VecDeque<(&'static str, &'static [&'static str])>>,
        replies: Mutex<VecDeque<Reply>>,
        asked: Mutex<Vec<(String, Vec<SocketAddr>)>>,
    }

    impl Net for Fake {
        async fn lookup(&self, host: &str) -> Option<Vec<IpAddr>> {
            let (name, all) = self.names.lock().unwrap().pop_front()?;
            assert_eq!(name, host);
            Some(all.iter().map(|ip| ip.parse().unwrap()).collect())
        }
        async fn get(&self, url: &reqwest::Url, to: &[SocketAddr]) -> Result<Reply, Refused> {
            let asked = (url.as_str().to_owned(), to.to_vec());
            self.asked.lock().unwrap().push(asked);
            self.replies.lock().unwrap().pop_front().ok_or(FAILED)
        }
    }

    async fn run(
        url: &str,
        names: &[(&'static str, &'static [&'static str])],
        moved: &[&str],
    ) -> (Result<String, Refused>, Vec<(String, Vec<SocketAddr>)>) {
        let mut replies: VecDeque<_> = moved.iter().map(|to| Reply::Moved((*to).into())).collect();
        replies.push_back(Reply::File(b"it".to_vec()));
        let net = Fake {
            names: Mutex::new(names.iter().copied().collect()),
            replies: Mutex::new(replies),
            asked: Mutex::default(),
        };
        let done = file(&net, url).await.map(|(bytes, from)| {
            assert_eq!(bytes, b"it");
            from.into()
        });
        (done, net.asked.into_inner().unwrap())
    }

    #[tokio::test]
    async fn only_checked_public_addresses_are_asked() {
        const OUT: &[&str] = &["93.184.216.34"];
        let (done, asked) = run("https://a.test/x", &[("a.test", OUT)], &[]).await;
        assert_eq!(done.unwrap(), "https://a.test/x");
        assert_eq!(asked[0].1, ["93.184.216.34:443".parse().unwrap()]);
        // One internal address among public ones is enough.
        const MIXED: &[&str] = &["93.184.216.34", "100.100.1.2"];
        let (done, asked) = run("https://a.test/x", &[("a.test", MIXED)], &[]).await;
        assert_eq!((done, asked.len()), (Err(INTERNAL), 0));
        // A redirect is checked like the first address, by name and by number.
        for next in [
            "https://169.254.169.254/latest",
            "https://[::1]/",
            "//10.0.0.1/",
        ] {
            let (done, asked) = run("https://a.test/x", &[("a.test", OUT)], &[next]).await;
            assert_eq!((done, asked.len()), (Err(INTERNAL), 1), "{next}");
        }
        for next in [
            "http://b.test/",
            "https://b.test:8443/",
            "https://u:p@b.test/",
        ] {
            let (done, _) = run("https://a.test/x", &[("a.test", OUT)], &[next]).await;
            assert_eq!(done, Err(ADDRESS), "{next}");
        }
        // The card names the address that gave the file.
        let two = [("a.test", OUT), ("xn--gthub-n2e.com", OUT)];
        let (done, asked) = run("https://a.test/x", &two, &["//g\u{456}thub.com/\u{202e}y"]).await;
        assert_eq!(done.unwrap(), asked[1].0);
        assert_eq!(asked[1].0, "https://xn--gthub-n2e.com/%E2%80%AEy");
        // The same name answers differently the second time.
        let changed: &[(_, &[&str])] = &[("a.test", OUT), ("a.test", &["127.0.0.1"])];
        let (done, asked) = run("https://a.test/x", changed, &["/y"]).await;
        assert_eq!((done, asked.len()), (Err(INTERNAL), 1));
        let again = [("a.test", OUT); 5];
        let (done, asked) = run("https://a.test/x", &again, &["/1", "/2", "/3", "/4"]).await;
        assert_eq!((done, asked.len()), (Err(ROUND), 4));
    }

    #[test]
    fn an_address_has_one_plain_form() {
        for (written, asked) in [
            ("https://g\u{456}thub.com/t", "https://xn--gthub-n2e.com/t"),
            (
                "https://a.test/\u{202e}nosj",
                "https://a.test/%E2%80%AEnosj",
            ),
            (
                "https://a\n.te\u{ad}s\tt/\u{200b}",
                "https://a.test/%E2%80%8B",
            ),
        ] {
            assert_eq!(address(written).unwrap().as_str(), asked);
        }
    }

    #[test]
    fn internal_ranges_are_not_public() {
        for ip in [
            "0.0.0.0",
            "10.1.1.1",
            "100.64.0.1",
            "100.127.255.255",
            "127.0.0.1",
            "169.254.1.1",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.1",
            "198.18.0.1",
            "224.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "::ffff:8.8.8.8",
            "64:ff9b::a00:1",
            "fe80::1",
            "fd7a:115c:a1e0::1",
            "ff02::1",
            "2002:a00:1::",
            "2001::1",
            "2001:db8::1",
        ] {
            assert!(!public(ip.parse().unwrap()), "{ip}");
        }
        for ip in [
            "8.8.8.8",
            "100.63.0.1",
            "100.128.0.1",
            "172.32.0.1",
            "2606:4700::1111",
        ] {
            assert!(public(ip.parse().unwrap()), "{ip}");
        }
    }
}
