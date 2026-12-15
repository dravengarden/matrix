//! Resolve through the host nameserver. The libc address-only interface
//! discards intermediate names. Require matching complete A and AAAA chains
//! over TCP and never perform search-domain expansion or fallback dialing.
use super::{Resolution, Resolver, canonical};
use anyhow::{Context, Result, bail, ensure};
use std::{
    io::{Read, Write},
    net::{IpAddr, SocketAddr, TcpStream},
    time::Duration,
};

pub struct HostResolver;
impl Resolver for HostResolver {
    fn resolve(&self, host: &str) -> Result<Resolution> {
        let server = std::fs::read_to_string("/etc/resolv.conf")?
            .lines()
            .find_map(|line| {
                let mut fields = line.split_whitespace();
                if fields.next()? != "nameserver" {
                    return None;
                }
                fields.next()?.parse::<IpAddr>().ok()
            })
            .context("no host nameserver")?;
        let mut a = query(server, host, 1)?;
        let aaaa = query(server, host, 28)?;
        ensure!(a.aliases == aaaa.aliases, "inconsistent DNS chains");
        a.addresses.extend(aaaa.addresses);
        Ok(a)
    }
}

fn query(server: IpAddr, host: &str, kind: u16) -> Result<Resolution> {
    let id = rand::random::<u16>();
    let mut request = id.to_be_bytes().to_vec();
    request.extend([1, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
    for label in canonical(host)?.split('.') {
        request.push(label.len() as u8);
        request.extend_from_slice(label.as_bytes());
    }
    request.push(0);
    request.extend(kind.to_be_bytes());
    request.extend([0, 1]);
    let timeout = Duration::from_secs(3);
    let mut conn = TcpStream::connect_timeout(&SocketAddr::new(server, 53), timeout)?;
    conn.set_read_timeout(Some(timeout))?;
    conn.set_write_timeout(Some(timeout))?;
    conn.write_all(&(request.len() as u16).to_be_bytes())?;
    conn.write_all(&request)?;
    let mut size = [0; 2];
    conn.read_exact(&mut size)?;
    let mut bytes = vec![0; usize::from(u16::from_be_bytes(size))];
    conn.read_exact(&mut bytes)?;
    decode(&bytes, id, host, kind)
}

struct Packet<'a> {
    bytes: &'a [u8],
    pos: usize,
}
impl<'a> Packet<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let data = self
            .bytes
            .get(self.pos..self.pos + n)
            .context("truncated DNS packet")?;
        self.pos += n;
        Ok(data)
    }
    fn word(&mut self) -> Result<u16> {
        Ok(u16::from_be_bytes(self.take(2)?.try_into()?))
    }
    fn name(&mut self) -> Result<String> {
        let mut labels = Vec::new();
        let mut end = None;
        for _ in 0..128 {
            let size = self.take(1)?[0];
            if size == 0 {
                if let Some(offset) = end {
                    self.pos = offset
                }
                return canonical(&labels.join("."));
            }
            if size >= 192 {
                let offset = usize::from(size & 63) * 256 + usize::from(self.take(1)?[0]);
                ensure!(offset < self.pos - 2, "forward DNS pointer");
                end.get_or_insert(self.pos);
                self.pos = offset;
            } else {
                ensure!(size <= 63, "invalid DNS label");
                let label = std::str::from_utf8(self.take(size.into())?)?;
                ensure!(
                    label
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || c == b'-'),
                    "invalid DNS label"
                );
                labels.push(label);
            }
        }
        bail!("excessive DNS indirection")
    }
}

fn decode(bytes: &[u8], id: u16, host: &str, kind: u16) -> Result<Resolution> {
    let mut p = Packet { bytes, pos: 0 };
    ensure!(
        p.word()? == id && p.word()? & 0xfa0f == 0x8000 && p.word()? == 1,
        "invalid DNS reply"
    );
    let records = p.word()?;
    p.take(4)?;
    ensure!(
        records <= 128 && p.name()? == host && p.word()? == kind && p.word()? == 1,
        "wrong DNS question"
    );
    let mut current = host.to_string();
    let mut aliases = Vec::new();
    let mut addresses = Vec::new();
    for _ in 0..records {
        ensure!(p.name()? == current, "unrelated DNS record");
        let ty = p.word()?;
        ensure!(p.word()? == 1, "invalid DNS class");
        p.take(4)?;
        let len = usize::from(p.word()?);
        match ty {
            5 if addresses.is_empty() && aliases.len() < 16 => {
                let end = p.pos + len;
                current = p.name()?;
                ensure!(
                    p.pos == end && !aliases.contains(&current) && current != host,
                    "invalid alias"
                );
                aliases.push(current.clone());
            }
            1 if kind == 1 && len == 4 => {
                addresses.push(IpAddr::from(<[u8; 4]>::try_from(p.take(len)?)?))
            }
            28 if kind == 28 && len == 16 => {
                addresses.push(IpAddr::from(<[u8; 16]>::try_from(p.take(len)?)?))
            }
            _ => bail!("unexpected DNS record"),
        }
    }
    Ok(Resolution { aliases, addresses })
}

#[test]
fn compressed_dns_fixture() {
    let mut bytes = vec![0, 1, 129, 128, 0, 1, 0, 1, 0, 0, 0, 0];
    bytes.extend(b"\x03api\x07example\x03org\x00\x00\x01\x00\x01");
    bytes.extend([192, 12, 0, 1, 0, 1, 0, 0, 0, 30, 0, 4, 8, 8, 8, 8]);
    let r = decode(&bytes, 1, "api.example.org", 1).unwrap();
    assert_eq!(r.addresses[0].to_string(), "8.8.8.8");
    bytes[2] |= 2;
    assert!(decode(&bytes, 1, "api.example.org", 1).is_err());
}
