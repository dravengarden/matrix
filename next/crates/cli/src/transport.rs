use reqwest::{
    Url,
    header::{AUTHORIZATION, HeaderValue},
};
use rustix::{
    fs::{Mode, OFlags, open},
    process::geteuid,
};
use std::{
    fs::File, io::Read, net::SocketAddr, os::unix::fs::MetadataExt, path::Path, str::FromStr,
};

#[derive(Clone)]
pub(super) enum Endpoint {
    Fixture(SocketAddr),
    Secure(Url),
}

impl FromStr for Endpoint {
    type Err = &'static str;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if let Ok(addr) = s.parse::<SocketAddr>()
            && addr.ip().is_loopback()
        {
            return Ok(Self::Fixture(addr));
        }
        let invalid = "expected an HTTPS origin or a loopback fixture address";
        let authority = s.strip_prefix("https://").ok_or(invalid)?;
        let name = authority.strip_suffix('/').unwrap_or(authority);
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-:".contains(&b))
            || name.ends_with(':')
        {
            return Err(invalid);
        }
        let url = Url::parse(s).map_err(|_| invalid)?;
        let domain = url.domain().ok_or(invalid)?;
        if domain.len() > 253
            || domain.split('.').any(|label| {
                label.is_empty()
                    || label.len() > 63
                    || label.starts_with('-')
                    || label.ends_with('-')
            })
            || url.port() == Some(0)
        {
            return Err(invalid);
        }
        Ok(Self::Secure(url))
    }
}

pub(super) struct Destination {
    url: String,
    credential: Option<String>,
}
impl Endpoint {
    pub(super) fn prepare(&self, path: Option<&Path>) -> Result<Destination, &'static str> {
        match (self, path) {
            (Self::Fixture(a), None) => Ok(Destination {
                url: format!("http://{a}{}", service_wire::PATH),
                credential: None,
            }),
            (Self::Fixture(_), Some(_)) => Err("credentials require HTTPS"),
            (Self::Secure(_), None) => Err("HTTPS requires --credential-file"),
            (Self::Secure(url), Some(path)) => {
                let token = credential(path)
                    .ok_or("expected a private, user-owned credential file with one token")?;
                Ok(Destination {
                    url: format!(
                        "{}{}",
                        url.origin().ascii_serialization(),
                        service_wire::PATH
                    ),
                    credential: Some(token),
                })
            }
        }
    }
}

impl Destination {
    pub(super) fn post(&self, client: &reqwest::Client) -> reqwest::RequestBuilder {
        let request = client.post(&self.url);
        if let Some(secret) = &self.credential {
            let mut value = HeaderValue::from_str(&format!("Bearer {secret}"))
                .expect("validated bearer characters");
            value.set_sensitive(true);
            request.header(AUTHORIZATION, value)
        } else {
            request
        }
    }

    pub(super) fn reflected(&self, bytes: &[u8]) -> bool {
        self.credential.as_ref().is_some_and(|secret| {
            bytes
                .windows(secret.len())
                .any(|part| part == secret.as_bytes())
        })
    }
}

fn credential(path: &Path) -> Option<String> {
    let fd = open(
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
        Mode::empty(),
    )
    .ok()?;
    let file = File::from(fd);
    let meta = file.metadata().ok()?;
    if !meta.is_file()
        || meta.uid() != geteuid().as_raw()
        || meta.mode() & 0o077 != 0
        || meta.mode() & 0o400 == 0
    {
        return None;
    }
    let mut text = String::new();
    file.take(4099).read_to_string(&mut text).ok()?;
    let token = text
        .strip_suffix("\r\n")
        .or_else(|| text.strip_suffix('\n'))
        .unwrap_or(&text);
    if token.is_empty()
        || token.len() > 4096
        || !token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._~+/=".contains(&b))
    {
        return None;
    }
    Some(token.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{OpenOptionsExt, symlink};
    #[test]
    fn only_a_private_regular_file_can_supply_a_sensitive_header() {
        let dir = std::env::temp_dir().join(format!("cli-test-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("token");
        File::options()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .unwrap();
        for bad in [
            "",
            "first\nsecond",
            " leading",
            "token\r",
            "a b",
            &"x".repeat(4097),
        ] {
            std::fs::write(&path, bad).unwrap();
            assert!(credential(&path).is_none());
        }
        std::fs::write(&path, "synthetic-token\n").unwrap();
        let endpoint =
            Endpoint::from_str(&format!("https://client-{}.invalid", std::process::id())).unwrap();
        assert!(endpoint.prepare(None).is_err());
        let target = endpoint.prepare(Some(&path)).unwrap();
        let request = target
            .post(&net::client(None).build().unwrap())
            .build()
            .unwrap();
        let value = &request.headers()[AUTHORIZATION];
        assert!(value.is_sensitive());
        assert!(value == "Bearer synthetic-token");
        assert!(!format!("{request:?}").contains("synthetic-token"));
        assert!(target.reflected(b"echo synthetic-token"));
        assert!(
            Endpoint::from_str("127.0.0.1:1234")
                .unwrap()
                .prepare(Some(&path))
                .is_err()
        );
        let link = dir.join("link");
        symlink(&path, &link).unwrap();
        assert!(credential(&link).is_none());
        assert!(credential(&dir).is_none());
        use std::os::unix::fs::PermissionsExt;
        for mode in [0o640, 0o604, 0o666] {
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
            assert!(credential(&path).is_none());
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
