use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

fn inventory() -> Value {
    json!({
        "schema": "openusage.limits.v2",
        "generatedAt":"2026-12-05T08:00:00Z",
        "errors":[{"text":"private error"}],
        "providers":[{
            "providerId":"private-provider",
            "accountKey":"account_0123456789abcdef",
            "accountLabel":"private@example.invalid",
            "providerFamily":"codex",
            "productName":"ChatGPT",
            "plan":"private workspace",
            "observedAt":"2026-12-05T07:59:30Z",
            "cacheState":"stale",
            "stale":true,
            "resources":[
                {"resourceId":"res_0123456789abcdef","label":"private key label","kind":"consumption","unit":"percent","used":33,"remaining":67,"limit":100,"estimated":false,"windowSeconds":604800,"observedAt":"2026-12-05T07:59:30Z","secret":"hidden"},
                {"resourceId":"res_abcdef0123456789","label":"unselected","kind":"balance","unit":"usd","remaining":500,"estimated":false}
            ]
        }]
    })
}

fn grant() -> Grant {
    make_grant(
        protocol::identifier().unwrap(),
        "Recipient".into(),
        "Team seat".into(),
        24,
        vec![Pool {
            account_key: "account_0123456789abcdef".into(),
            resource_id: "res_0123456789abcdef".into(),
        }],
        &inventory(),
    )
    .unwrap()
}

#[test]
fn projection_limits_resources_and_fields_per_grant() {
    let grant = grant();
    let first = projection::project(&inventory(), &grant);
    assert!(protocol::valid_snapshot(&first));
    assert_eq!(
        first["providers"][0]["resources"].as_array().unwrap().len(),
        1
    );
    assert_eq!(first["providers"][0]["resources"][0]["remaining"], 67);
    assert_eq!(
        first["providers"][0]["resources"][0]["observedAt"],
        "2026-12-05T07:59:30Z"
    );
    let text = first.to_string();
    for secret in ["private", "hidden", "unselected", "0123456789abcdef"] {
        assert!(!text.contains(secret));
    }
    let mut replaced = inventory();
    replaced["providers"][0]["accountKey"] = json!("account_aaaaaaaaaaaaaaaa");
    assert_eq!(
        projection::project(&replaced, &grant)["providers"],
        json!([])
    );
    let mut invalid = first.clone();
    invalid["providers"][0]["privateUrl"] = json!("https://private.invalid");
    assert!(!protocol::valid_snapshot(&invalid));

    let mut rescoped = inventory();
    rescoped["providers"][0]["resources"][0]["resourceId"] = json!("res_ffffffffffffffff");
    assert_eq!(
        projection::project(&rescoped, &grant)["providers"],
        json!([])
    );

    let mut unshareable = inventory();
    unshareable["providers"][0]["resources"][0]["shareable"] = json!(false);
    assert_eq!(
        projection::project(&unshareable, &grant)["providers"],
        json!([])
    );
}

#[test]
fn pairing_is_one_time_and_revocation_survives_reload() {
    let directory = std::env::temp_dir().join(protocol::identifier().unwrap());
    std::fs::create_dir(&directory).unwrap();
    let store = directory.join("grants.json");
    let code = protocol::secret().unwrap();
    let grant = grant();
    let mut state = State {
        address: "192.168.1.2:6740".parse().unwrap(),
        certificate: String::new(),
        store: store.clone(),
        active: HashMap::new(),
        pending: HashMap::from([(
            protocol::fingerprint(code.as_bytes()),
            Pending {
                grant: grant.clone(),
                expires_at: protocol::now() + INVITE_MS,
            },
        )]),
        last_access: HashMap::new(),
    };
    let (status, response) = state.record(Route::Pair, &code);
    assert_eq!(status, StatusCode::OK);
    assert_eq!(state.record(Route::Pair, &code).0, StatusCode::FORBIDDEN);
    let credential = response["credential"].as_str().unwrap();
    let persisted = std::fs::read_to_string(&store).unwrap();
    assert!(!persisted.contains(&code));
    assert!(!persisted.contains(credential));
    state.active = read_grants(&store).unwrap();
    assert!(state.active.contains_key(&grant.id));
    state.active.get_mut(&grant.id).unwrap().grant.expires_at = 0;
    assert_eq!(state.record(Route::Limits, credential).0, StatusCode::GONE);
    state.active.remove(&grant.id);
    write_grants(&store, &state.active).unwrap();
    state.active = read_grants(&store).unwrap();
    assert_eq!(
        state.record(Route::Limits, credential).0,
        StatusCode::FORBIDDEN
    );
    std::fs::remove_file(store).unwrap();
    std::fs::remove_dir(directory).unwrap();
}

async fn send_retry(build: impl Fn() -> reqwest::RequestBuilder) -> reqwest::Response {
    let mut last = None;
    for _ in 0..8 {
        match build().send().await {
            Ok(response) => return response,
            Err(error) => last = Some(error),
        }
    }
    panic!("request failed after retries: {:?}", last);
}

#[tokio::test]
async fn pinned_tls_accepts_only_the_share_routes_and_correct_identity() {
    let identity = Identity::generate().unwrap();
    let other = Identity::generate().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let SocketAddr::V4(address) = listener.local_addr().unwrap() else {
        panic!("expected IPv4")
    };
    let handled = Arc::new(AtomicUsize::new(0));
    let counter = handled.clone();
    let handler: transport::Handle = Arc::new(move |route, _| {
        assert!(matches!(route, Route::Limits));
        counter.fetch_add(1, Ordering::Relaxed);
        (StatusCode::OK, json!({"ok":true}))
    });
    let server = tokio::spawn(transport::serve(
        listener,
        address.port(),
        identity.acceptor().unwrap(),
        handler,
        |peer| peer.ip().is_loopback(),
    ));
    let url = format!("https://{}:{}", protocol::HOST, address.port());
    let client = transport::client(address, &identity.certificate).unwrap();
    let credential = protocol::secret().unwrap();
    let route = |path| format!("{url}{path}");
    // Local TLS filters can intercept a loopback handshake and answer with a
    // plaintext block page; retry connect failures without relaxing the
    // route/identity assertions below.
    assert_eq!(
        send_retry(|| client
            .get(route(protocol::LIMITS_PATH))
            .bearer_auth(&credential))
        .await
        .status(),
        StatusCode::OK
    );
    let shell = send_retry(|| client.get(route(protocol::MOBILE_PATH))).await;
    assert_eq!(shell.status(), StatusCode::OK);
    assert_eq!(
        shell
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok()),
        Some("text/html; charset=utf-8")
    );
    let shell_body = transport::read_body(shell).await.unwrap();
    let shell_text = String::from_utf8(shell_body).unwrap();
    assert!(shell_text.contains("只读额度"));
    assert!(!shell_text.contains(&credential));
    assert_eq!(
        send_retry(|| client.get(route("/v1/doctor")).bearer_auth(&credential))
            .await
            .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        send_retry(|| client.get(route(protocol::LIMITS_PATH)))
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        send_retry(|| client
            .get(route(protocol::LIMITS_PATH))
            .bearer_auth(&credential)
            .header("Origin", "https://test.invalid"))
        .await
        .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        send_retry(|| client
            .get(route(protocol::LIMITS_PATH))
            .bearer_auth(&credential)
            .header("Origin", &url))
        .await
        .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        send_retry(|| client
            .get(route(protocol::LIMITS_PATH))
            .bearer_auth(&credential)
            .header("x-pad", "a".repeat(9 * 1024)))
        .await
        .status(),
        StatusCode::REQUEST_HEADER_FIELDS_TOO_LARGE
    );
    assert!(transport::client(address, &other.certificate)
        .unwrap()
        .get(route(protocol::LIMITS_PATH))
        .bearer_auth(&credential)
        .send()
        .await
        .is_err());
    assert_eq!(handled.load(Ordering::Relaxed), 1);
    assert!(!protocol::private_address(SocketAddr::V4(address)));
    server.abort();
}

#[tokio::test]
async fn mobile_shell_is_available_over_the_pinned_ip_identity_without_opening_limits() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let SocketAddr::V4(address) = listener.local_addr().unwrap() else {
        panic!("expected IPv4")
    };
    let identity = Identity::generate_for(address).unwrap();
    let handler: transport::Handle = Arc::new(|_, _| (StatusCode::OK, json!({"ok":true})));
    let server = tokio::spawn(transport::serve(
        listener,
        address.port(),
        identity.acceptor().unwrap(),
        handler,
        |peer| peer.ip().is_loopback(),
    ));
    let client = transport::client(address, &identity.certificate).unwrap();
    let ip_url = format!("https://{address}");
    let pair = format!("{ip_url}{}", protocol::INVITE_PATH);
    for (origin, expected) in [
        (ip_url.as_str(), StatusCode::OK),
        ("https://test.invalid", StatusCode::BAD_REQUEST),
        ("null", StatusCode::BAD_REQUEST),
    ] {
        assert_eq!(
            send_retry(|| client
                .post(&pair)
                .header("Origin", origin)
                .bearer_auth(protocol::secret().unwrap()))
            .await
            .status(),
            expected
        );
    }
    assert_eq!(
        send_retry(|| client.post(&pair).header("Origin", &ip_url))
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
    let shell = send_retry(|| client.get(format!("{ip_url}{}", protocol::MOBILE_PATH))).await;
    assert_eq!(shell.status(), StatusCode::OK);
    assert_eq!(
        shell
            .headers()
            .get("referrer-policy")
            .and_then(|value| value.to_str().ok()),
        Some("no-referrer")
    );
    let csp = shell
        .headers()
        .get("content-security-policy")
        .and_then(|value| value.to_str().ok())
        .unwrap();
    assert!(csp.contains("form-action 'none'"));
    let shell_with_query = send_retry(|| {
        client.get(format!(
            "{ip_url}{}?invite=should-not-pass",
            protocol::MOBILE_PATH
        ))
    })
    .await;
    assert_eq!(shell_with_query.status(), StatusCode::NOT_FOUND);
    let limits = send_retry(|| {
        client
            .get(format!("{ip_url}{}", protocol::LIMITS_PATH))
            .bearer_auth(protocol::secret().unwrap())
    })
    .await;
    assert_eq!(limits.status(), StatusCode::OK);
    let unauthorized =
        send_retry(|| client.get(format!("{ip_url}{}", protocol::LIMITS_PATH))).await;
    assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);
    let bad_host = send_retry(|| {
        client
            .get(format!("{ip_url}{}", protocol::LIMITS_PATH))
            .bearer_auth(protocol::secret().unwrap())
            .header("Host", "attacker.invalid")
    })
    .await;
    assert_eq!(bad_host.status(), StatusCode::BAD_REQUEST);
    server.abort();
}
