use std::fmt::Write as _;

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::oneshot,
};

use super::*;

async fn fake_http(response: String) -> (Url, oneshot::Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("listener");
    let address = listener.local_addr().expect("address");
    let (request_sender, request_receiver) = oneshot::channel();
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("accept");
        let mut request = vec![0_u8; 8 * 1024];
        let length = socket.read(&mut request).await.expect("read request");
        let _ = request_sender.send(String::from_utf8_lossy(&request[..length]).into_owned());
        socket
            .write_all(response.as_bytes())
            .await
            .expect("write response");
    });
    (
        Url::parse(&format!("http://{address}/players")).expect("URL"),
        request_receiver,
    )
}

fn response(status: &str, headers: &[(&str, String)], body: &str) -> String {
    let mut response = format!("HTTP/1.1 {status}\r\nConnection: close\r\n");
    for (name, value) in headers {
        let _ = write!(response, "{name}: {value}\r\n");
    }
    response.push_str("\r\n");
    response.push_str(body);
    response
}

#[tokio::test]
async fn summaries_use_bounded_request_and_normalize_trusted_fields() {
    let body = r#"{"response":{"players":[{"steamid":"76561198000000001","personaname":"Player","profileurl":"https://steamcommunity.com/profiles/76561198000000001/","avatarfull":"https://avatars.steamstatic.com/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa_full.jpg","realname":"Real Name","loccountrycode":"cn","personastate":1}]}}"#;
    let (endpoint, request) = fake_http(response(
        "200 OK",
        &[
            ("Content-Type", "application/json".to_owned()),
            ("Content-Length", body.len().to_string()),
        ],
        body,
    ))
    .await;
    let client = SteamProfileClient::with_endpoint(
        SecretString::new("secret-key"),
        endpoint,
        Duration::from_secs(2),
    )
    .expect("client");
    let profiles = client
        .summaries(&["76561198000000001".to_owned()])
        .await
        .expect("profiles");

    assert_eq!(profiles[0].persona_name, "Player");
    assert_eq!(profiles[0].country_code.as_deref(), Some("CN"));
    assert_eq!(
        profiles[0].avatar_url.as_ref().and_then(Url::host_str),
        Some("avatars.steamstatic.com")
    );
    let request = request.await.expect("captured request");
    assert!(request.starts_with("GET /players?"));
    assert!(request.contains("steamids=76561198000000001"));
}

#[tokio::test]
async fn summaries_do_not_follow_redirects() {
    let (endpoint, _) = fake_http(response(
        "302 Found",
        &[("Location", "https://evil.example/".to_owned())],
        "",
    ))
    .await;
    let client = SteamProfileClient::with_endpoint(
        SecretString::new("secret-key"),
        endpoint,
        Duration::from_secs(2),
    )
    .expect("client");
    let error = client
        .summaries(&["76561198000000001".to_owned()])
        .await
        .expect_err("redirect must fail");
    assert!(matches!(
        error,
        IntegrationError::HttpStatus { status: 302, .. }
    ));
}

#[tokio::test]
async fn summaries_reject_declared_oversize_before_reading_body() {
    let (endpoint, _) = fake_http(response(
        "200 OK",
        &[(
            "Content-Length",
            (MAXIMUM_PROFILE_RESPONSE_BYTES + 1).to_string(),
        )],
        "",
    ))
    .await;
    let client = SteamProfileClient::with_endpoint(
        SecretString::new("secret-key"),
        endpoint,
        Duration::from_secs(2),
    )
    .expect("client");
    let error = client
        .summaries(&["76561198000000001".to_owned()])
        .await
        .expect_err("oversize must fail");
    assert!(matches!(error, IntegrationError::ResponseLimit(_)));
}

#[tokio::test]
async fn summaries_reject_more_than_one_hundred_ids_without_http() {
    let client = SteamProfileClient::new(SecretString::new("secret-key")).expect("client");
    let ids = (0..=MAXIMUM_STEAM_PROFILE_IDS)
        .map(|index| format!("7656119{index:010}"))
        .collect::<Vec<_>>();
    assert!(matches!(
        client.summaries(&ids).await,
        Err(IntegrationError::InvalidInput(_))
    ));
}

#[test]
fn avatar_boundary_rejects_ssrf_shapes() {
    assert!(
        validate_avatar_url(
            &Url::parse(
                "https://avatars.steamstatic.com/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa_full.jpg"
            )
            .unwrap()
        )
        .is_ok()
    );
    for url in [
        "http://avatars.steamstatic.com/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa_full.jpg",
        "https://evil.example/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa_full.jpg",
        "https://avatars.steamstatic.com.evil.example/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa_full.jpg",
        "https://avatars.steamstatic.com/../../metadata",
        "https://avatars.steamstatic.com/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa_full.jpg?next=http://127.0.0.1",
    ] {
        assert!(
            validate_avatar_url(&Url::parse(url).unwrap()).is_err(),
            "{url}"
        );
    }
}

#[test]
fn steam_id_requires_a_public_individual_desktop_identity() {
    assert!(is_steam_id("76561198000000001"));
    for invalid in [
        "72057598332895233", // account type 0
        "76561193665298433", // instance 0
        "76561197960265728", // account id 0
    ] {
        assert_eq!(invalid.len(), 17);
        assert!(!is_steam_id(invalid), "{invalid}");
    }
}

#[test]
fn image_mime_is_derived_from_bytes() {
    assert_eq!(
        detect_steam_avatar_mime(&[0xff, 0xd8, 0xff, 0x00]),
        Some("image/jpeg")
    );
    assert_eq!(
        detect_steam_avatar_mime(b"\x89PNG\r\n\x1a\nrest"),
        Some("image/png")
    );
    assert_eq!(
        detect_steam_avatar_mime(b"RIFF0000WEBPrest"),
        Some("image/webp")
    );
    assert_eq!(detect_steam_avatar_mime(b"<svg></svg>"), None);
}
