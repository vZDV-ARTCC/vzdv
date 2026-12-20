//! The VATSIM sign-in and the Discord account link, end to end through the site's routes,
//! with a local server standing in for VATSIM's and Discord's OAuth APIs.
//!
//! A callback only goes on with the `state` its own session was given when the flow
//! started, and signing in gives the session a new id.

use super::auth::tests::TestApp;
use crate::{discord, shared::UserInfo};
use axum::{
    Form, Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode, header},
    routing::{get, post},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{Arc, Mutex},
};
use vzdv::{
    config::Config,
    sql::{self, Controller},
    vatsim::oauth_redirect_start,
};

const SIGN_IN_ERROR: &str = "Sign-in failed: the sign-in was not started from this browser or has expired. Please sign in again.";
const DISCORD_ERROR: &str = "Discord account not linked: the link was not started from this page or has expired. Please try again.";

/// The controller who signs in. A VATSIM code is the CID the stand-in signs in.
const CID: u32 = 1000001;
/// Someone else with their own session on the site.
const OTHER_CID: u32 = 1000002;
/// Discord accounts to link. A Discord code is the user ID the stand-in links.
const FIRST_DISCORD_ID: &str = "300000000000000001";
const SECOND_DISCORD_ID: &str = "300000000000000002";
/// A state no session was given.
const WRONG_STATE: &str = "0123456789abcdef0123456789abcdef";

// The stand-in's endpoints, which also name its request counts
const VATSIM_TOKEN: &str = "/oauth/token";
const VATSIM_USER: &str = "/api/user";
const DISCORD_TOKEN: &str = "/v10/oauth2/token";
const DISCORD_ME: &str = "/oauth2/@me";

type Counts = Arc<Mutex<HashMap<&'static str, usize>>>;

/// A local server standing in for VATSIM's and Discord's OAuth APIs, counting the
/// requests to each endpoint. While it's up, the site's Discord calls on this thread go
/// to it; the test's config sends its VATSIM calls there.
struct StandIn {
    addr: SocketAddr,
    counts: Counts,
}

impl StandIn {
    async fn start() -> Self {
        let counts = Counts::default();
        let app = Router::new()
            .route(VATSIM_TOKEN, post(vatsim_token))
            .route(VATSIM_USER, get(vatsim_user))
            .route(DISCORD_TOKEN, post(discord_token))
            .route(DISCORD_ME, get(discord_me))
            .with_state(counts.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        discord::TEST_API_BASE.set(Some(format!("http://{addr}")));
        Self { addr, counts }
    }

    /// The config's `oauth_url_base` for VATSIM.
    fn vatsim_base(&self) -> String {
        format!("http://{}/", self.addr)
    }

    fn requests(&self, endpoint: &str) -> usize {
        self.counts
            .lock()
            .unwrap()
            .get(endpoint)
            .copied()
            .unwrap_or_default()
    }

    fn vatsim_requests(&self) -> usize {
        self.requests(VATSIM_TOKEN) + self.requests(VATSIM_USER)
    }

    fn discord_requests(&self) -> usize {
        self.requests(DISCORD_TOKEN) + self.requests(DISCORD_ME)
    }
}

impl Drop for StandIn {
    fn drop(&mut self) {
        discord::TEST_API_BASE.set(None);
    }
}

fn count(counts: &Counts, endpoint: &'static str) {
    *counts.lock().unwrap().entry(endpoint).or_default() += 1;
}

/// The bearer token a request carries.
fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
}

async fn vatsim_token(State(counts): State<Counts>, Json(body): Json<Value>) -> Json<Value> {
    count(&counts, VATSIM_TOKEN);
    let code = body["code"].as_str().unwrap_or_default();
    Json(json!({
        "scopes": ["full_name", "email", "vatsim_details"],
        "token_type": "Bearer",
        "expires_in": 604800,
        "access_token": format!("vatsim-{code}"),
        "refresh_token": "refresh",
    }))
}

async fn vatsim_user(
    State(counts): State<Counts>,
    headers: HeaderMap,
) -> Result<Json<Value>, StatusCode> {
    count(&counts, VATSIM_USER);
    let cid = bearer(&headers)
        .and_then(|token| token.strip_prefix("vatsim-"))
        .ok_or(StatusCode::UNAUTHORIZED)?;
    Ok(Json(json!({
        "data": {
            "cid": cid,
            "personal": {
                "name_first": "Test",
                "name_last": "Controller",
                "name_full": "Test Controller",
                "email": "test@example.invalid",
            },
            "vatsim": {
                "rating": { "id": 5, "long": "Senior Student", "short": "S3" },
                "pilotrating": { "id": 0, "long": "No Pilot Rating", "short": "NEW" },
                "division": { "id": "USA", "name": "United States" },
                "region": { "id": "AMAS", "name": "Americas" },
                "subdivision": { "id": null, "name": null },
            },
        },
    })))
}

async fn discord_token(
    State(counts): State<Counts>,
    Form(form): Form<HashMap<String, String>>,
) -> Json<Value> {
    count(&counts, DISCORD_TOKEN);
    let code = form.get("code").map(String::as_str).unwrap_or_default();
    Json(json!({ "token_type": "Bearer", "access_token": format!("discord-{code}") }))
}

async fn discord_me(
    State(counts): State<Counts>,
    headers: HeaderMap,
) -> Result<Json<Value>, StatusCode> {
    count(&counts, DISCORD_ME);
    let id = bearer(&headers)
        .and_then(|token| token.strip_prefix("discord-"))
        .ok_or(StatusCode::UNAUTHORIZED)?;
    Ok(Json(json!({ "user": { "id": id } })))
}

/// The `state` value at the start of `text`'s first `state=`.
fn state_param(text: &str) -> String {
    let start = text.find("state=").expect("a state parameter") + "state=".len();
    let state: String = text[start..]
        .chars()
        .take_while(char::is_ascii_hexdigit)
        .collect();
    assert_eq!(state.len(), 32, "{text}");
    state
}

/// The `state` in the Discord page's link to Discord.
fn state_in_discord_link(page: &str) -> String {
    let link = page
        .find("scope=identify")
        .expect("the link to Discord on the page");
    state_param(&page[link..])
}

/// Start a sign-in: the session's cookie and the state it was given.
async fn start_sign_in(app: &TestApp) -> (String, String) {
    let response = app.get("/auth/log_in", None).await;
    assert_eq!(response.status, StatusCode::SEE_OTHER);
    let location = response.location.expect("a redirect to VATSIM");
    assert!(location.contains("state="), "{location}");
    let cookie = response.cookie.expect("a session for the sign-in");
    (cookie, state_param(&location))
}

/// Sign in through the stand-in as `cid`: the signed-in session's cookie.
async fn sign_in(app: &TestApp, cid: u32) -> String {
    let (cookie, state) = start_sign_in(app).await;
    let response = app
        .get(
            &format!("/auth/callback?code={cid}&state={state}"),
            Some(&cookie),
        )
        .await;
    assert_eq!(response.status, StatusCode::OK);
    response.cookie.expect("the signed-in session's cookie")
}

/// The CID the session with this cookie is signed in as.
async fn signed_in_cid(app: &TestApp, cookie: &str) -> Option<u32> {
    let response = app.get("/test/whoami", Some(cookie)).await;
    assert_eq!(response.status, StatusCode::OK);
    let user: Option<UserInfo> = serde_json::from_str(&response.body).unwrap();
    user.map(|user| user.cid)
}

/// The session's flashed messages, as (level, message).
async fn flashed(app: &TestApp, cookie: &str) -> Vec<(String, String)> {
    let response = app.get("/test/flashed", Some(cookie)).await;
    assert_eq!(response.status, StatusCode::OK);
    let messages: Vec<Value> = serde_json::from_str(&response.body).unwrap();
    messages
        .iter()
        .map(|m| {
            (
                m["level"].as_str().unwrap().to_owned(),
                m["message"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

async fn controller(app: &TestApp, cid: u32) -> Option<Controller> {
    sqlx::query_as(sql::GET_CONTROLLER_BY_CID)
        .bind(cid)
        .fetch_optional(&app.state.db)
        .await
        .unwrap()
}

async fn discord_id(app: &TestApp, cid: u32) -> Option<String> {
    controller(app, cid)
        .await
        .expect("the controller's row")
        .discord_id
}

/// The audit log's messages, oldest first.
async fn log_messages(app: &TestApp) -> Vec<String> {
    sqlx::query_scalar("SELECT message FROM log ORDER BY id")
        .fetch_all(&app.state.db)
        .await
        .unwrap()
}

/// The links to VATSIM and Discord are what they were, with the state added at the end.
#[test]
fn oauth_links_only_gain_the_state() {
    let mut config = Config::default();
    config.vatsim.oauth_url_base = "https://auth.vatsim.net/".to_owned();
    config.vatsim.oauth_client_id = "123".to_owned();
    config.vatsim.oauth_client_callback_url = "https://example.invalid/auth/callback".to_owned();
    config.discord.auth.client_id = "456".to_owned();
    config.discord.auth.redirect_uri = "https://example.invalid/user/discord/callback".to_owned();
    assert_eq!(
        oauth_redirect_start(&config, WRONG_STATE),
        format!(
            "https://auth.vatsim.net/oauth/authorize?response_type=code&client_id=123&redirect_uri=https://example.invalid/auth/callback&scope=full_name email vatsim_details&state={WRONG_STATE}"
        )
    );
    assert_eq!(
        discord::get_oauth_link(&config, WRONG_STATE),
        format!(
            "https://discord.com/oauth2/authorize?client_id=456&response_type=code&redirect_uri=https://example.invalid/user/discord/callback&scope=identify&state={WRONG_STATE}"
        )
    );
}

/// AC1: a Discord link callback without the state the site gave this session links
/// nothing, asks Discord nothing, and tells the user so.
#[tokio::test]
async fn ac1_discord_callback_without_the_session_state_links_nothing() {
    let stand_in = StandIn::start().await;
    let app = TestApp::with_vatsim(false, &stand_in.vatsim_base()).await;
    let user = sign_in(&app, CID).await;
    // someone else's state, from their own session's Discord page
    let other = sign_in(&app, OTHER_CID).await;
    let other_state = state_in_discord_link(&app.get("/user/discord", Some(&other)).await.body);
    let first_state = state_in_discord_link(&app.get("/user/discord", Some(&user)).await.body);
    assert_ne!(first_state, other_state);

    for (case, query) in [
        ("no state", "code=X".to_owned()),
        ("a wrong state", format!("code=X&state={WRONG_STATE}")),
        (
            "a state issued to a different session",
            format!("code=X&state={other_state}"),
        ),
        (
            "this session's earlier state, used up by a refused callback",
            format!("code=X&state={first_state}"),
        ),
    ] {
        // the user has the Discord page open, so the session has a pending state
        let page = app.get("/user/discord", Some(&user)).await;
        assert_eq!(page.status, StatusCode::OK, "{case}");
        assert!(!page.body.contains(DISCORD_ERROR), "{case}");

        let response = app
            .get(&format!("/user/discord/callback?{query}"), Some(&user))
            .await;
        assert_eq!(response.status, StatusCode::SEE_OTHER, "{case}");
        assert_eq!(
            response.location.as_deref(),
            Some("/user/discord"),
            "{case}"
        );
        let page = app.get("/user/discord", Some(&user)).await;
        assert_eq!(page.status, StatusCode::OK, "{case}");
        assert!(page.body.contains(DISCORD_ERROR), "{case}");

        assert_eq!(discord_id(&app, CID).await, None, "{case}");
        assert_eq!(stand_in.discord_requests(), 0, "{case}");
        assert!(
            !log_messages(&app)
                .await
                .iter()
                .any(|m| m.starts_with("Set Discord ID")),
            "{case}"
        );
        // still signed in as themselves
        assert_eq!(signed_in_cid(&app, &user).await, Some(CID), "{case}");
    }
}

/// How a refused sign-in callback differs from the one VATSIM would send.
#[derive(Debug, Clone, Copy)]
enum BadCallback {
    NoState,
    WrongState,
    /// The state the sign-in was given, opened without that sign-in's session.
    RightStateOtherSession,
    /// The state the sign-in was given, after a refused callback used it up.
    UsedUpState,
}

/// AC2: a sign-in callback without the state the site gave this session signs nobody in
/// and asks VATSIM nothing. Starting the sign-in again works: that's what someone halfway
/// through signing in when this is deployed sees.
#[tokio::test]
async fn ac2_sign_in_callback_without_the_session_state_signs_nobody_in() {
    let stand_in = StandIn::start().await;
    let app = TestApp::with_vatsim(false, &stand_in.vatsim_base()).await;

    for case in [
        BadCallback::NoState,
        BadCallback::WrongState,
        BadCallback::RightStateOtherSession,
        BadCallback::UsedUpState,
    ] {
        let (cookie_a, state) = start_sign_in(&app).await;
        let (query, cookie) = match case {
            BadCallback::NoState => (format!("code={CID}"), Some(cookie_a.as_str())),
            BadCallback::WrongState => (
                format!("code={CID}&state={WRONG_STATE}"),
                Some(cookie_a.as_str()),
            ),
            BadCallback::RightStateOtherSession => (format!("code={CID}&state={state}"), None),
            BadCallback::UsedUpState => {
                let refused = app
                    .get(&format!("/auth/callback?code={CID}"), Some(&cookie_a))
                    .await;
                assert_eq!(refused.location.as_deref(), Some("/"));
                (format!("code={CID}&state={state}"), Some(cookie_a.as_str()))
            }
        };
        let response = app.get(&format!("/auth/callback?{query}"), cookie).await;
        assert_eq!(response.status, StatusCode::SEE_OTHER, "{case:?}");
        assert_eq!(response.location.as_deref(), Some("/"), "{case:?}");
        // the session the callback came with, or the one made for its message
        let session = match cookie {
            Some(cookie) => cookie.to_owned(),
            None => response.cookie.clone().expect("a session for the message"),
        };
        assert_eq!(signed_in_cid(&app, &session).await, None, "{case:?}");
        assert_eq!(signed_in_cid(&app, &cookie_a).await, None, "{case:?}");
        let messages = flashed(&app, &session).await;
        assert!(!messages.is_empty(), "{case:?}");
        for message in messages {
            assert_eq!(
                message,
                ("Error".to_owned(), SIGN_IN_ERROR.to_owned()),
                "{case:?}"
            );
        }

        assert_eq!(stand_in.vatsim_requests(), 0, "{case:?}");
        assert!(controller(&app, CID).await.is_none(), "{case:?}");
        assert!(
            !log_messages(&app)
                .await
                .iter()
                .any(|m| m.starts_with("Completed log in")),
            "{case:?}"
        );
    }

    // starting again signs in
    let cookie = sign_in(&app, CID).await;
    assert_eq!(signed_in_cid(&app, &cookie).await, Some(CID));
    assert_eq!(stand_in.vatsim_requests(), 2);
    assert!(controller(&app, CID).await.is_some());
    assert_eq!(
        log_messages(&app).await,
        vec![format!("Completed log in for {CID}")]
    );
}

/// AC3, and the normal sign-in: signing in gives the session a new id, and the id it had
/// before opens nothing.
#[tokio::test]
async fn ac3_sign_in_gives_the_session_a_new_id() {
    let stand_in = StandIn::start().await;
    let app = TestApp::with_vatsim(false, &stand_in.vatsim_base()).await;

    let (cookie_a, state) = start_sign_in(&app).await;
    // a second tab starting a sign-in gets the same state, so either tab can finish
    let again = app.get("/auth/log_in", Some(&cookie_a)).await;
    assert_eq!(state_param(&again.location.unwrap()), state);

    let response = app
        .get(
            &format!("/auth/callback?code={CID}&state={state}"),
            Some(&cookie_a),
        )
        .await;
    assert_eq!(response.status, StatusCode::OK);
    assert!(response.body.contains("Login complete"));
    let cookie_b = response.cookie.expect("a new session id");
    assert_ne!(cookie_b, cookie_a);
    assert_eq!(stand_in.requests(VATSIM_TOKEN), 1);
    assert_eq!(stand_in.requests(VATSIM_USER), 1);

    assert_eq!(signed_in_cid(&app, &cookie_a).await, None);
    assert_eq!(signed_in_cid(&app, &cookie_b).await, Some(CID));
    let page = app.get("/user/discord", Some(&cookie_a)).await;
    assert_eq!(page.status, StatusCode::SEE_OTHER);
    assert_eq!(page.location.as_deref(), Some("/"));
    let page = app.get("/user/discord", Some(&cookie_b)).await;
    assert_eq!(page.status, StatusCode::OK);

    let row = controller(&app, CID).await.expect("the controller's row");
    assert_eq!(
        (row.first_name.as_str(), row.last_name.as_str()),
        ("Test", "Controller")
    );
    assert_eq!(row.email, "test@example.invalid");
    assert_eq!(row.rating, 5);
    assert_eq!(
        log_messages(&app).await,
        vec![format!("Completed log in for {CID}")]
    );
}

/// The normal Discord link: the account is linked, and the audit log says what it replaced.
#[tokio::test]
async fn normal_discord_link_links_the_account() {
    let stand_in = StandIn::start().await;
    let app = TestApp::with_vatsim(false, &stand_in.vatsim_base()).await;
    let user = sign_in(&app, CID).await;

    let page = app.get("/user/discord", Some(&user)).await;
    assert_eq!(page.status, StatusCode::OK);
    let state = state_in_discord_link(&page.body);
    // a second tab gets the same link, so either tab can finish
    let page = app.get("/user/discord", Some(&user)).await;
    assert_eq!(state_in_discord_link(&page.body), state);

    let response = app
        .get(
            &format!("/user/discord/callback?code={FIRST_DISCORD_ID}&state={state}"),
            Some(&user),
        )
        .await;
    assert_eq!(response.status, StatusCode::SEE_OTHER);
    assert_eq!(response.location.as_deref(), Some("/user/discord"));
    assert_eq!(
        discord_id(&app, CID).await.as_deref(),
        Some(FIRST_DISCORD_ID)
    );
    assert_eq!(stand_in.requests(DISCORD_TOKEN), 1);
    assert_eq!(stand_in.requests(DISCORD_ME), 1);
    let page = app.get("/user/discord", Some(&user)).await;
    assert!(page.body.contains("Discord account linked"));
    assert!(!page.body.contains(DISCORD_ERROR));
    assert!(log_messages(&app).await.contains(&format!(
        "Set Discord ID for controller {CID} to {FIRST_DISCORD_ID} (was none)"
    )));

    // linking another account, with the state the page gave the session this time
    // (the page doesn't show its link to a user who has linked an account)
    let state = app.get("/test/discord_state", Some(&user)).await.body;
    let response = app
        .get(
            &format!("/user/discord/callback?code={SECOND_DISCORD_ID}&state={state}"),
            Some(&user),
        )
        .await;
    assert_eq!(response.location.as_deref(), Some("/user/discord"));
    assert_eq!(
        discord_id(&app, CID).await.as_deref(),
        Some(SECOND_DISCORD_ID)
    );
    assert_eq!(stand_in.discord_requests(), 4);
    assert!(log_messages(&app).await.contains(&format!(
        "Set Discord ID for controller {CID} to {SECOND_DISCORD_ID} (was {FIRST_DISCORD_ID})"
    )));
}

/// #62: the sign-in and the Discord link through the site's whole router, with its check
/// against requests from other sites. Their callbacks are GETs that arrive from VATSIM's and
/// Discord's pages, so they pass, and the sign-in still gives the session a new id. Logging
/// out is a POST: it works from the site's own page and is refused from another site.
#[tokio::test]
async fn sign_in_and_discord_link_through_the_cross_site_check() {
    use axum::body::Body;
    use tower::ServiceExt;

    const VATSIM_PAGE: &str = "https://auth.vatsim.net/";
    const DISCORD_PAGE: &str = "https://discord.com/";

    let stand_in = StandIn::start().await;
    let app = TestApp::with_vatsim(false, &stand_in.vatsim_base()).await;
    let store = tower_sessions_sqlx_store::SqliteStore::new(app.state.db.clone());
    let site = crate::load_router(tower_sessions::SessionManagerLayer::new(store), &app.state)
        .with_state(app.state.clone());
    // (status, redirect, the session cookie the response set, body)
    let send = |method: &'static str,
                uri: String,
                cookie: Option<String>,
                headers: Vec<(header::HeaderName, &'static str)>| {
        let site = site.clone();
        async move {
            let mut request = axum::http::Request::builder().method(method).uri(uri);
            if let Some(cookie) = cookie {
                request = request.header(header::COOKIE, cookie);
            }
            for (name, value) in headers {
                request = request.header(name, value);
            }
            let response = site
                .oneshot(request.body(Body::empty()).unwrap())
                .await
                .unwrap();
            let value = |name| {
                response
                    .headers()
                    .get(name)
                    .map(|v| v.to_str().unwrap().to_owned())
            };
            let location = value(header::LOCATION);
            let cookie = value(header::SET_COOKIE).map(|c| c.split(';').next().unwrap().to_owned());
            let status = response.status();
            let body = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            (
                status,
                location,
                cookie,
                String::from_utf8_lossy(&body).into_owned(),
            )
        }
    };
    // the login page sends a signed-in user home, anyone else to VATSIM
    let signed_in = |cookie: &String| {
        let request = send(
            "GET",
            "/auth/log_in".to_owned(),
            Some(cookie.clone()),
            vec![],
        );
        async move { request.await.1.as_deref() == Some("/") }
    };

    // the sign-in starts from the site's own link, and VATSIM sends the browser back
    let (status, location, started, _) = send("GET", "/auth/log_in".to_owned(), None, vec![]).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let state = state_param(&location.expect("a redirect to VATSIM"));
    let started = started.expect("a session for the sign-in");
    let (status, _, user, body) = send(
        "GET",
        format!("/auth/callback?code={CID}&state={state}"),
        Some(started.clone()),
        vec![(header::REFERER, VATSIM_PAGE)],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("Login complete"));
    let user = user.expect("a new session id");
    assert_ne!(user, started);
    assert!(signed_in(&user).await);
    assert!(!signed_in(&started).await);

    // linking Discord: the page's link, then Discord sends the browser back
    let (status, _, _, page) = send(
        "GET",
        "/user/discord".to_owned(),
        Some(user.clone()),
        vec![],
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let state = state_in_discord_link(&page);
    let (status, location, _, _) = send(
        "GET",
        format!("/user/discord/callback?code={FIRST_DISCORD_ID}&state={state}"),
        Some(user.clone()),
        vec![(header::REFERER, DISCORD_PAGE)],
    )
    .await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert_eq!(location.as_deref(), Some("/user/discord"));
    assert_eq!(
        discord_id(&app, CID).await.as_deref(),
        Some(FIRST_DISCORD_ID)
    );

    // logging out from another site is refused; from the site's own page it works
    let (status, _, _, _) = send(
        "POST",
        "/auth/logout".to_owned(),
        Some(user.clone()),
        vec![(header::ORIGIN, "https://evil.example")],
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(signed_in(&user).await);
    let (status, location, _, _) = send(
        "POST",
        "/auth/logout".to_owned(),
        Some(user.clone()),
        vec![(header::ORIGIN, super::auth::tests::SITE)],
    )
    .await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert_eq!(location.as_deref(), Some("/"));
    assert!(!signed_in(&user).await);
}
