use super::*;
use axum::body::to_bytes;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;

const ID: &str = "0123456789abcdef0123456789abcdef";

struct Fixture {
    client: reqwest::Client,
    root: String,
}

impl TranslatorConnection for Fixture {
    fn request(&self, method: Method, path: &str, owner: &str) -> reqwest::RequestBuilder {
        self.client
            .request(method, format!("{}/{path}", self.root))
            .header("x-fixture-owner", owner)
    }
}

fn translator(root: String) -> Translator {
    let _ = rustls::crypto::ring::default_provider().install_default();
    Translator {
        connection: Arc::new(Fixture {
            client: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap(),
            root,
        }),
        owner: "user-1".to_owned(),
    }
}

/// A service that answers one request, and returns what it was asked.
async fn service(answer: String) -> (Translator, tokio::task::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let root = format!("http://{}", listener.local_addr().unwrap());
    let asked = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = vec![0_u8; 8192];
        let read = stream.read(&mut request).await.unwrap();
        stream.write_all(answer.as_bytes()).await.unwrap();
        String::from_utf8_lossy(&request[..read]).into_owned()
    });
    (translator(root), asked)
}

fn http(status: &str, headers: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

#[test]
fn only_a_translation_id_and_a_plain_reader_reach_the_service() {
    assert_eq!(
        document_path(ID, "/events", Some("a-1")),
        Some(format!("v1/translations/{ID}/events?reader=a-1"))
    );
    for id in ["", "..", "../../admin", &ID[1..], &ID.to_uppercase()] {
        assert_eq!(document_path(id, "/focus", None), None, "{id:?}");
    }
    for reader in ["", "a&b=c", "a#b", "a/b", &"a".repeat(101)] {
        assert_eq!(document_path(ID, "", Some(reader)), None, "{reader:?}");
    }
}

#[tokio::test]
async fn a_request_names_its_owner_and_the_service_headers_stay_behind() {
    let answer = http(
        "200 OK",
        "Set-Cookie: a=b\r\nServer: private\r\n",
        "{\"id\":1}",
    );
    let (translator, asked) = service(answer).await;
    let response = translator
        .forward(Method::POST, "v1/translations", Some(Bytes::from("{}")))
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(response.headers().get(header::SET_COOKIE).is_none());
    assert!(response.headers().get(header::SERVER).is_none());
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let body = to_bytes(response.into_body(), 1024).await.unwrap();
    assert_eq!(&body[..], b"{\"id\":1}");
    let asked = asked.await.unwrap();
    assert!(asked.starts_with("POST /v1/translations HTTP/1.1"));
    assert!(asked.contains("x-fixture-owner: user-1"));
}

#[tokio::test]
async fn a_refused_controller_does_not_sign_the_reader_out() {
    for status in ["401 Unauthorized", "403 Forbidden", "302 Found", "500 Oops"] {
        let (translator, _) = service(http(status, "", "")).await;
        let response = translator.forward(Method::PUT, "v1/x", None).await;
        assert_eq!(response.status(), StatusCode::BAD_GATEWAY, "{status}");
    }
    // The reader opens a translation again that the service has forgotten.
    let (translator, _) = service(http("404 Not Found", "", "{}")).await;
    let response = translator.forward(Method::PUT, "v1/x", None).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn an_unreachable_service_is_unavailable_without_its_address() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    drop(listener);
    let response = translator(format!("http://{address}"))
        .forward(Method::POST, "v1/translations", None)
        .await;
    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
    let body = to_bytes(response.into_body(), 1024).await.unwrap();
    assert!(!String::from_utf8_lossy(&body).contains(&address));
}

#[tokio::test]
async fn events_pass_as_they_come_and_end_with_the_controller() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let translator = translator(format!("http://{}", listener.local_addr().unwrap()));
    let service = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = [0_u8; 4096];
        let _ = stream.read(&mut request).await.unwrap();
        stream
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\nevent: ready\n\n",
            )
            .await
            .unwrap();
        // Never ends by itself; returns once the Controller has hung up.
        stream.read(&mut request).await.unwrap_or(0)
    });
    let (stop, shutdown) = tokio::sync::watch::channel(false);
    let response = translator
        .stream("v1/translations/x/events", shutdown)
        .await;
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "text/event-stream"
    );
    let mut body = response.into_body().into_data_stream();
    let first = body.next().await.unwrap().unwrap();
    assert_eq!(&first[..], b"event: ready\n\n");
    stop.send(true).unwrap();
    assert!(body.next().await.is_none());
    drop(body);
    assert_eq!(service.await.unwrap(), 0);
}
