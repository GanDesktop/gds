use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

async fn read_http_post(stream: &mut TcpStream) -> (String, String) {
    let mut buf = Vec::new();
    let mut chunk = [0_u8; 2048];
    let head_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
        let n = stream.read(&mut chunk).await.unwrap();
        assert!(n > 0, "unexpected EOF reading token request");
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let content_len = head
        .lines()
        .find_map(|line| {
            let (k, v) = line.split_once(':')?;
            k.eq_ignore_ascii_case("content-length")
                .then(|| v.trim().parse::<usize>().ok())
                .flatten()
        })
        .unwrap_or(0);
    let mut body = buf[head_end + 4..].to_vec();
    while body.len() < content_len {
        let n = stream.read(&mut chunk).await.unwrap();
        assert!(n > 0, "unexpected EOF reading token body");
        body.extend_from_slice(&chunk[..n]);
    }
    (
        head,
        String::from_utf8_lossy(&body[..content_len]).into_owned(),
    )
}

async fn spawn_mock_token_server(
    responses: Vec<String>,
) -> (
    String,
    Arc<AtomicUsize>,
    tokio::task::JoinHandle<Vec<String>>,
) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = Arc::clone(&hits);
    let handle = tokio::spawn(async move {
        let mut seen_bodies = Vec::new();
        for resp_json in responses {
            let (mut stream, _) = listener.accept().await.unwrap();
            hits_srv.fetch_add(1, Ordering::SeqCst);
            let (_, body) = read_http_post(&mut stream).await;
            seen_bodies.push(body);
            let wire = format!(
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{resp_json}",
                resp_json.len()
            );
            stream.write_all(wire.as_bytes()).await.unwrap();
            stream.flush().await.unwrap();
        }
        seen_bodies
    });
    (
        format!("http://127.0.0.1:{}/token", addr.port()),
        hits,
        handle,
    )
}

#[test]
fn pkce_s256_matches_rfc7636_vector() {
    let pkce =
        PkceChallenge::from_verifier_and_state("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk", "st");
    assert_eq!(
        pkce.challenge,
        "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
    );
    assert_eq!(pkce.state, "st");

    let generated = PkceChallenge::generate();
    assert_eq!(generated.verifier.len(), 43);
    assert!(!generated.challenge.is_empty());
    assert!(!generated.state.is_empty());
}

#[tokio::test]
async fn oauth_loopback_callback_exchange_and_refresh_token_rotation() {
    let cb = LoopbackOAuthCallback::bind("/oauth2/callback")
        .await
        .unwrap();
    let redirect_uri = cb.redirect_uri().to_owned();
    let endpoints = OAuthEndpoints::google();
    let pkce = PkceChallenge::generate();
    let auth_url = cb
        .authorization_url(&endpoints, "client-123", &pkce, Some("atlas@example.com"))
        .unwrap();
    let qp: std::collections::HashMap<_, _> = auth_url.query_pairs().into_owned().collect();
    assert_eq!(
        qp.get("code_challenge_method").map(String::as_str),
        Some("S256")
    );
    assert_eq!(qp.get("access_type").map(String::as_str), Some("offline"));
    assert_eq!(qp.get("state"), Some(&pkce.state));
    assert_eq!(
        qp.get("login_hint").map(String::as_str),
        Some("atlas@example.com")
    );

    // Send /favicon.ico first (must receive 404 and keep waiting), then the valid callback.
    let addr = auth_url
        .query_pairs()
        .find(|(k, _)| k == "redirect_uri")
        .map(|(_, v)| Url::parse(&v).unwrap())
        .unwrap();
    let port = addr.port().unwrap();
    let expected_state = pkce.state.clone();
    let (_cancel_tx, cancel_rx) = oneshot::channel();
    let browser = tokio::spawn(async move {
        let mut fav = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        fav.write_all(b"GET /favicon.ico HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
            .await
            .unwrap();
        let mut fav_resp = String::new();
        fav.read_to_string(&mut fav_resp).await.unwrap();
        assert!(fav_resp.starts_with("HTTP/1.1 404"));

        let mut ok_req = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let req = format!(
            "GET /oauth2/callback?code=code-xyz&state={expected_state} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"
        );
        ok_req.write_all(req.as_bytes()).await.unwrap();
        let mut ok_resp = String::new();
        ok_req.read_to_string(&mut ok_resp).await.unwrap();
        assert!(ok_resp.starts_with("HTTP/1.1 200 OK"));
        assert!(ok_resp.contains("text/html"));
    });
    let code = cb.wait_for_code(&pkce.state, cancel_rx).await.unwrap();
    browser.await.unwrap();
    assert_eq!(code, "code-xyz");

    // Verify state mismatch detection.
    let cb2 = LoopbackOAuthCallback::bind("/oauth2/callback")
        .await
        .unwrap();
    let port2 = Url::parse(cb2.redirect_uri()).unwrap().port().unwrap();
    let (_tx2, rx2) = oneshot::channel();
    let bad_browser = tokio::spawn(async move {
        let mut req = TcpStream::connect(("127.0.0.1", port2)).await.unwrap();
        req.write_all(
            b"GET /oauth2/callback?code=abc&state=wrong-state HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
        )
        .await
        .unwrap();
        let mut resp = String::new();
        req.read_to_string(&mut resp).await.unwrap();
    });
    let mismatch = cb2.wait_for_code("expected-state", rx2).await;
    bad_browser.await.unwrap();
    assert!(matches!(mismatch, Err(OAuthError::StateMismatch)));

    // Mock token endpoint: 1st request exchanges code, 2nd rotates refresh_token.
    let (token_url, hits, srv) = spawn_mock_token_server(vec![
        r#"{"access_token":"tok-1","refresh_token":"ref-1","expires_in":3600,"token_type":"Bearer","scope":"cal"}"#.to_owned(),
        r#"{"access_token":"tok-2","refresh_token":"ref-2","expires_in":1800}"#.to_owned(),
    ])
    .await;

    let grant = exchange_code(
        &token_url,
        "client-123",
        Some("sec-abc"),
        &redirect_uri,
        &code,
        &pkce.verifier,
        1_000,
        None,
    )
    .await
    .unwrap();
    assert_eq!(grant.access_token, "tok-1");
    assert_eq!(grant.refresh_token.as_deref(), Some("ref-1"));
    assert_eq!(grant.expires_at_unix, Some(4_600));
    assert_eq!(grant.client_secret.as_deref(), Some("sec-abc"));

    let creds = CredentialStore::in_memory();
    creds
        .store(
            "google-test",
            "GDS Calendar: Google Test",
            &AccountSecret::OAuth(grant),
        )
        .await
        .unwrap();

    // Not expired yet -> skips HTTP completely.
    let fresh = ensure_fresh_access_token(
        "google-test",
        "Google Test",
        &token_url,
        "client-123",
        &creds,
        2_000,
        None,
    )
    .await
    .unwrap();
    assert_eq!(fresh.access_token, "tok-1");
    assert_eq!(hits.load(Ordering::SeqCst), 1);

    // Within 60s skew -> triggers refresh and rotates refresh_token in keyring.
    let rotated = ensure_fresh_access_token(
        "google-test",
        "Google Test",
        &token_url,
        "client-123",
        &creds,
        4_550,
        None,
    )
    .await
    .unwrap();
    assert_eq!(rotated.access_token, "tok-2");
    assert_eq!(rotated.refresh_token.as_deref(), Some("ref-2"));
    assert_eq!(rotated.scope.as_deref(), Some("cal"));
    assert_eq!(rotated.client_secret.as_deref(), Some("sec-abc"));
    assert_eq!(hits.load(Ordering::SeqCst), 2);

    let persisted = creds.load("google-test").await.unwrap().unwrap();
    assert_eq!(persisted, AccountSecret::OAuth(rotated));

    let bodies = srv.await.unwrap();
    assert!(bodies[0].contains("grant_type=authorization_code"));
    assert!(bodies[0].contains("code_verifier="));
    assert!(bodies[1].contains("grant_type=refresh_token"));
    assert!(bodies[1].contains("refresh_token=ref-1"));
    assert!(bodies[1].contains("client_secret=sec-abc"));
}
