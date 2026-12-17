//! Local Cardea peer for HTTP contracts. The Controller still performs the
//! normal HTTPS, signed ID token, nonce and single-use challenge checks.
use super::*;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    sync::Arc,
};

// Loopback-only Ed25519 leaf, for the deterministic test key below.
const LEAF: &str = "MIIBYDCCARKgAwIBAgIUcaBVuljKGPYnViAaV1db4f81j4EwBQYDK2VwMBQxEjAQBgNVBAMMCWxvY2FsaG9zdDAeFw0yNjEyMTQwOTE2MzNaFw00NjEyMDkwOTE2MzNaMBQxEjAQBgNVBAMMCWxvY2FsaG9zdDAqMAUGAytlcAMhAP0XJDhaoMdbZPt4zWAvodmR/ev3axPFjtcC6sg16fYYo3YwdDAdBgNVHQ4EFgQUXgdFRyGAsaw7/3IR+EZTbObJCpQwHwYDVR0jBBgwFoAUXgdFRyGAsaw7/3IR+EZTbObJCpQwDwYDVR0RBAgwBocEfwAAATAMBgNVHRMBAf8EAjAAMBMGA1UdJQQMMAoGCCsGAQUFBwMBMAUGAytlcANBAKu22ha3xXdY7//whhlK6+Ml2CM/KxLduhvBB5g+BDIUn3x0UoK8u2pnNkVBjkR+ZtzywDYIvKOmHLaHKDethgE=";

pub fn assertion(challenge: &str) -> Value {
    let signature = SigningKey::from_bytes(&[11; 32]).sign(challenge.as_bytes());
    json!({"signature":URL_SAFE_NO_PAD.encode(signature.to_bytes())})
}

pub async fn issuer() -> Result<(OidcProvider, tokio::task::JoinHandle<()>)> {
    serving(true).await
}

/// Cardea after the owner's app passkeys were closed: it answers 409.
pub async fn issuer_without_passkeys() -> Result<(OidcProvider, tokio::task::JoinHandle<()>)> {
    serving(false).await
}

async fn serving(registered: bool) -> Result<(OidcProvider, tokio::task::JoinHandle<()>)> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let origin = format!("https://{}", listener.local_addr()?);
    let mut provider = OidcProvider::cardea_device_fixture(&origin);
    let leaf = STANDARD.decode(LEAF)?;
    provider.http = reqwest::Client::builder()
        .no_proxy()
        .add_root_certificate(reqwest::Certificate::from_der(&leaf)?)
        .build()?;
    let mut key = vec![
        0x30, 0x2e, 2, 1, 0, 0x30, 5, 6, 3, 0x2b, 0x65, 0x70, 4, 0x22, 4, 0x20,
    ];
    key.extend([9; 32]);
    let tls = Arc::new(
        rustls::ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(
                vec![leaf.into()],
                rustls::pki_types::PrivatePkcs8KeyDer::from(key).into(),
            )?,
    );
    let task = tokio::spawn(async move {
        let mut pending = HashMap::new();
        while let Ok((socket, _)) = listener.accept().await {
            let config = tls.clone();
            let origin = origin.clone();
            pending = tokio::task::spawn_blocking(move || {
                serve(&config, &origin, socket, &mut pending, registered).unwrap();
                pending
            })
            .await
            .unwrap();
        }
    });
    Ok((provider, task))
}

fn serve(
    config: &Arc<rustls::ServerConfig>,
    origin: &str,
    socket: tokio::net::TcpStream,
    pending: &mut HashMap<String, String>,
    registered: bool,
) -> Result<()> {
    let tcp = socket.into_std()?;
    tcp.set_nonblocking(false)?;
    tcp.set_read_timeout(Some(Duration::from_secs(5)))?;
    let tls = rustls::ServerConnection::new(config.clone())?;
    let mut stream = BufReader::new(rustls::StreamOwned::new(tls, tcp));
    let mut headers = String::new();
    while !headers.ends_with("\r\n\r\n") {
        anyhow::ensure!(
            stream.read_line(&mut headers)? > 0 && headers.len() < 16384,
            "request headers"
        );
    }
    let length: usize = headers
        .to_ascii_lowercase()
        .lines()
        .find_map(|s| s.strip_prefix("content-length: "))
        .context("length")?
        .parse()?;
    anyhow::ensure!(length < 16384, "fixture body");
    let mut bytes = vec![0; length];
    stream.read_exact(&mut bytes)?;
    let body: Value = serde_json::from_slice(&bytes)?;
    let status = if registered { "200 OK" } else { "409 Conflict" };
    let result=if !registered{
        json!({"error":"passkey_unavailable"})
    }else if headers.starts_with("POST /v1/consumer-passkey/options "){
        let challenge=pkce_challenge(&new_session_token()?).unwrap();
        pending.insert(challenge.clone(),body["nonce"].as_str().context("nonce")?.into());
        json!({"schema":CONSUMER_PASSKEY_OPTIONS_SCHEMA,"challenge_id":challenge,"expires_in":120,"publicKey":{"challenge":challenge,"userVerification":"required"}})
    }else{
        anyhow::ensure!(headers.starts_with("POST /v1/consumer-passkey/verify "),"unexpected endpoint");
        let challenge=body["challenge_id"].as_str().context("challenge")?;
        let nonce=pending.remove(challenge).context("consumed")?;
        let signature=URL_SAFE_NO_PAD.decode(body["response"]["signature"].as_str().context("signature")?)?;
        SigningKey::from_bytes(&[11;32]).verifying_key().verify_strict(challenge.as_bytes(),&Signature::from_slice(&signature)?)?;
        let now=now_seconds()?;
        let header=encode_json(&json!({"alg":"EdDSA","kid":"cardea-2026","typ":"JWT"})).unwrap();
        let claims=encode_json(&json!({"iss":origin,"sub":"draven","nonce":nonce,"aud":"cowboy-production","iat":now,"exp":now+120})).unwrap();
        let unsigned=format!("{header}.{claims}");
        let signature=SigningKey::from_bytes(&[7;32]).sign(unsigned.as_bytes());
        let token=format!("{unsigned}.{}",URL_SAFE_NO_PAD.encode(signature.to_bytes()));
        json!({"schema":CONSUMER_PASSKEY_RESULT_SCHEMA,"subject":"draven","authenticated_at":now,"id_token":token,"session_policy":{"schema":CONSUMER_SESSION_POLICY_SCHEMA,"lifetime_seconds":3600}})
    }.to_string();
    write!(
        stream.get_mut(),
        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{result}",
        result.len()
    )?;
    stream.get_mut().flush()?;
    Ok(())
}
