//! Adapted from actor_runtime/workerd_executor.rs at
//! 68e580ad7ad79c634f211474a3e522253b27a265. Fixed-length isolate replies only.
use anyhow::{Context, Result, ensure};
use tokio::io::{AsyncRead, AsyncReadExt, BufReader};

pub async fn response(stream: impl AsyncRead + Unpin, limit: usize) -> Result<Vec<u8>> {
    let mut reader = BufReader::new(stream);
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        ensure!(head.len() < 16384, "oversized isolate headers");
        head.push(reader.read_u8().await?);
    }
    let mut lines = std::str::from_utf8(&head[..head.len() - 4])?.split("\r\n");
    let status = lines.next().context("missing status")?;
    let thrown = status.starts_with("HTTP/1.1 422 ");
    ensure!(
        thrown || status == "HTTP/1.1 200 OK",
        "unexpected isolate status {status}"
    );
    let mut length = None;
    for line in lines {
        let (key, value) = line.split_once(':').context("invalid header")?;
        ensure!(
            !key.is_empty()
                && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                && !value.contains(char::is_control),
            "invalid header"
        );
        ensure!(
            !key.eq_ignore_ascii_case("transfer-encoding"),
            "unsupported framing"
        );
        if key.eq_ignore_ascii_case("content-length") {
            let digits = value.trim();
            ensure!(
                length.is_none() && digits.bytes().all(|b| b.is_ascii_digit()),
                "invalid length"
            );
            let n = digits.parse::<usize>()?;
            ensure!(
                n <= if thrown { 4096 } else { limit },
                "oversized isolate response"
            );
            length = Some(n);
        }
    }
    let mut body = vec![0; length.context("missing length")?];
    reader.read_exact(&mut body).await?;
    if thrown {
        anyhow::bail!("Pack threw: {}", String::from_utf8_lossy(&body));
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn bounded_framing() {
        for header in [
            "Content-Length: 3",
            "Content-Length: 1\r\nContent-Length: 2",
            "Transfer-Encoding: chunked\r\nContent-Length: 2",
            "Content-Length: +2",
            "Missing: length",
            "Malformed",
        ] {
            let raw = format!("HTTP/1.1 200 OK\r\n{header}\r\n\r\n{{}}");
            assert!(response(raw.as_bytes(), 4).await.is_err(), "{header}");
        }
        let raw = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}";
        assert_eq!(response(&raw[..], 2).await.unwrap(), b"{}");
        assert!(response(&raw[..], 1).await.is_err());
        let head = vec![b'x'; 16385];
        assert!(
            response(&head[..], 1)
                .await
                .unwrap_err()
                .to_string()
                .contains("oversized")
        );
    }
}
