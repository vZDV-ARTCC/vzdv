//! App middleware functions.

use crate::shared::{AppState, SESSION_USER_INFO_KEY, UserInfo, refresh_roster_status};
use axum::{
    extract::{Request, State},
    middleware::Next,
    response::Response,
};
use chrono::Utc;
use log::{debug, error, warn};
use std::{
    collections::HashSet,
    sync::{Arc, LazyLock},
};
use tower_sessions::{Expiry, Session};
use vzdv::sql::{self, Resource};

static IGNORE_PATHS: LazyLock<HashSet<&str>> = LazyLock::new(|| HashSet::from(["/favicon.ico"]));

/// Cookie expiration duration (hours).
pub const SESSION_INACTIVITY_WINDOW: i64 = 24;

/// How long a session goes without being extended again (seconds).
const SESSION_EXTEND_INTERVAL: i64 = 60 * 60;

/// Key for when the session was last extended (Unix seconds).
const SESSION_LAST_EXTENDED_KEY: &str = "LAST_EXTENDED";

/// Simple logging middleware.
///
/// Logs the method, path, and response code to debug
/// if processing returned a successful code, and to
/// warn otherwise.
pub async fn logging(request: Request, next: Next) -> Response {
    let uri = request.uri().clone();
    let path = uri.path();
    if !IGNORE_PATHS.contains(path) {
        let method = request.method().clone();
        let response = next.run(request).await;
        let s = format!("{} {} {}", method, path, response.status().as_u16());
        if response.status().is_success() || response.status().is_redirection() {
            debug!("{s}");
        } else {
            warn!("{s}");
        }
        response
    } else {
        next.run(request).await
    }
}

/// The file name an `/assets/` request asks for, as sent (still percent-encoded): exactly
/// what the old `path[8..]` slice gave for an asset path. `None` for any other path.
fn asset_file_name(path: &str) -> Option<&str> {
    path.strip_prefix("/assets/")
        .filter(|name| !name.is_empty())
}

/// Middleware to record a logged-in user accessing an asset static endpoint.
///
/// This middleware updates the database (in a Tokio task) with the date of the user
/// opening the resource's file.
///
/// Only paths under `/assets/` are tracked. The route layer also wraps the other routes
/// of `endpoints::router`, which pass straight through; the path is never sliced by position.
///
/// Nothing currently requires these records: initialing a resource doesn't check them.
/// Note that the live Caddy config serves `/assets` itself, so in production these
/// requests don't reach the app at all.
pub async fn asset_access(
    State(state): State<Arc<AppState>>,
    session: Session,
    request: Request,
    next: Next,
) -> Response {
    let Some(path) = asset_file_name(request.uri().path()).map(str::to_owned) else {
        return next.run(request).await;
    };
    if let Ok(Some(user_info)) = session.get::<UserInfo>(SESSION_USER_INFO_KEY).await {
        tokio::spawn(async move {
            let resource: Result<Option<Resource>, sqlx::Error> =
                sqlx::query_as(sql::GET_RESOURCE_BY_FILE_NAME)
                    .bind(&path)
                    .fetch_optional(&state.db)
                    .await;
            match resource {
                Ok(Some(resource)) => {
                    let upsert_res = sqlx::query(sql::UPSERT_SOP_ACCESS)
                        .bind(user_info.cid)
                        .bind(resource.id)
                        .bind(Utc::now())
                        .execute(&state.db)
                        .await;
                    if let Err(e) = upsert_res {
                        error!(
                            "Error updating resource access time for {} {}: {e}",
                            user_info.cid, resource.id
                        );
                    }
                }
                Err(e) => {
                    error!("Error in resource access middleware getting resources from the DB: {e}")
                }
                _ => {}
            }
        });
    }
    next.run(request).await
}

/// Middleware to extend the `tower_sessions` session cookie on the user's browser.
///
/// The cookie's initial duration covers how long the cookie will last between
/// site visits, as this middleware extends the duration of the cookie by the
/// same amount when the user visits any page on the site.
///
/// Extending it writes the session row to the DB, so it happens at most once every
/// `SESSION_EXTEND_INTERVAL`: the session records when it was last extended. A session
/// therefore ends between 23 and 24 hours after the user's last request.
///
/// The user's roster status is refreshed first, before the handler, so the page (and the
/// IDS roster gate) sees it: one read per request, and a write only when it changed.
///
/// The extension runs after the handler, so a session the handler ended (logging out) is
/// not written back, and one it started is saved once. A request without a session
/// (a visitor who isn't logged in) writes nothing.
pub async fn extend_session(
    State(state): State<Arc<AppState>>,
    session: Session,
    request: Request,
    next: Next,
) -> Response {
    // a failure here shouldn't take down every page
    if let Err(e) = refresh_roster_status(&state.db, &session).await {
        error!("Could not refresh roster status: {e}");
    }
    let response = next.run(request).await;
    let now = Utc::now().timestamp();
    match session.get::<i64>(SESSION_LAST_EXTENDED_KEY).await {
        Ok(last_extended) => {
            if needs_extension(last_extended, now) && !session.is_empty().await {
                session.set_expiry(Some(Expiry::OnInactivity(time::Duration::hours(
                    SESSION_INACTIVITY_WINDOW,
                ))));
                if let Err(e) = session.insert(SESSION_LAST_EXTENDED_KEY, now).await {
                    warn!("Could not record the session's extension time: {e}");
                }
            }
        }
        Err(e) => warn!("Could not read the session's extension time: {e}"),
    }
    response
}

/// Whether a session last extended at `last_extended` (Unix seconds) is extended at `now`.
fn needs_extension(last_extended: Option<i64>, now: i64) -> bool {
    match last_extended {
        Some(last) => !(0..SESSION_EXTEND_INTERVAL).contains(&(now - last)),
        None => true,
    }
}

#[cfg(test)]
mod tests {
    //! Requests go through the site's own router and session layers, on the in-memory DB
    //! of the auth tests. SQLite triggers count every write of a session row.

    use super::*;
    use crate::endpoints::auth::tests::{SITE, TestApp};
    use axum::{
        Router,
        body::Body,
        http::{Method, Request, StatusCode, header},
    };
    use sqlx::SqlitePool;
    use std::collections::HashMap;
    use time::OffsetDateTime;
    use tower::ServiceExt;
    use tower_sessions::{
        SessionManagerLayer, SessionStore,
        session::{Id, Record},
    };
    use tower_sessions_sqlx_store::SqliteStore;

    /// The site's router, its session store and its DB.
    struct App {
        router: Router,
        store: SqliteStore,
        db: SqlitePool,
    }

    struct TestResponse {
        status: StatusCode,
        location: Option<String>,
        /// The session cookie, if the response set one.
        cookie: Option<String>,
        cache_control: Option<String>,
    }

    impl App {
        async fn new() -> Self {
            let state = TestApp::new(false).await.state;
            let db = state.db.clone();
            let store = SqliteStore::new(db.clone());
            store.migrate().await.unwrap();
            for statement in [
                "CREATE TABLE session_writes (n INTEGER NOT NULL)",
                "INSERT INTO session_writes VALUES (0)",
                "CREATE TRIGGER session_inserted AFTER INSERT ON tower_sessions \
                 BEGIN UPDATE session_writes SET n = n + 1; END",
                "CREATE TRIGGER session_updated AFTER UPDATE ON tower_sessions \
                 BEGIN UPDATE session_writes SET n = n + 1; END",
            ] {
                sqlx::query(statement).execute(&db).await.unwrap();
            }
            // as in `main`
            let sessions_layer = SessionManagerLayer::new(store.clone()).with_expiry(
                Expiry::OnInactivity(time::Duration::hours(SESSION_INACTIVITY_WINDOW)),
            );
            let router = crate::load_router(sessions_layer, &state).with_state(state);
            Self { router, store, db }
        }

        /// How many times a session row has been written.
        async fn writes(&self) -> i64 {
            sqlx::query_scalar("SELECT n FROM session_writes")
                .fetch_one(&self.db)
                .await
                .unwrap()
        }

        /// Put the test user on the roster in the DB. Their session still says they
        /// aren't, so the roster refresh changes it.
        async fn put_on_roster(&self) {
            sqlx::query(
                "INSERT INTO controller (cid, first_name, last_name, is_on_roster) \
                 VALUES (1234567, 'Test', 'User', TRUE)",
            )
            .execute(&self.db)
            .await
            .unwrap();
        }

        /// The roster status stored in the session's row.
        async fn stored_on_roster(&self, session: Id) -> bool {
            let record = self.store.load(&session).await.unwrap().unwrap();
            let user_info: UserInfo =
                serde_json::from_value(record.data[SESSION_USER_INFO_KEY].clone()).unwrap();
            user_info.on_roster
        }

        /// How many session rows there are.
        async fn session_rows(&self) -> i64 {
            sqlx::query_scalar("SELECT COUNT(*) FROM tower_sessions")
                .fetch_one(&self.db)
                .await
                .unwrap()
        }

        /// The session of a logged-in user who isn't on the roster, last extended at
        /// `last_extended`.
        async fn log_in(&self, last_extended: Option<i64>) -> Id {
            let user_info = UserInfo {
                cid: 1_234_567,
                first_name: "Test".to_owned(),
                last_name: "User".to_owned(),
                is_home: true,
                on_roster: false,
                is_some_staff: false,
                is_named_staff: false,
                is_training_staff: false,
                is_event_staff: false,
                is_admin: false,
            };
            let mut data = HashMap::from([(
                SESSION_USER_INFO_KEY.to_owned(),
                serde_json::to_value(user_info).unwrap(),
            )]);
            if let Some(last_extended) = last_extended {
                data.insert(SESSION_LAST_EXTENDED_KEY.to_owned(), last_extended.into());
            }
            let mut record = Record {
                id: Id::default(),
                data,
                expiry_date: OffsetDateTime::now_utc() + time::Duration::hours(23),
            };
            self.store.create(&mut record).await.unwrap();
            record.id
        }

        async fn get(&self, uri: &str, session: Option<Id>) -> TestResponse {
            self.send(Method::GET, uri, session).await
        }

        /// A POST from one of the site's pages, with its `Origin`, as the log out button sends it.
        async fn post(&self, uri: &str, session: Option<Id>) -> TestResponse {
            self.send(Method::POST, uri, session).await
        }

        async fn send(&self, method: Method, uri: &str, session: Option<Id>) -> TestResponse {
            let mut request = Request::builder().method(method.clone()).uri(uri);
            if method != Method::GET {
                request = request.header(header::ORIGIN, SITE);
            }
            if let Some(id) = session {
                request = request.header(header::COOKIE, format!("id={id}"));
            }
            let response = self
                .router
                .clone()
                .oneshot(request.body(Body::empty()).unwrap())
                .await
                .unwrap();
            let header_value = |name| {
                response
                    .headers()
                    .get(name)
                    .map(|v| v.to_str().unwrap().to_owned())
            };
            TestResponse {
                status: response.status(),
                location: header_value(header::LOCATION),
                cookie: header_value(header::SET_COOKIE)
                    .map(|c| c.split(';').next().unwrap_or_default().to_owned()),
                cache_control: header_value(header::CACHE_CONTROL),
            }
        }

        /// Whether the session is logged in: the login page then sends the user home
        /// instead of to VATSIM.
        async fn logged_in(&self, session: Id) -> bool {
            self.get("/auth/log_in", Some(session))
                .await
                .location
                .as_deref()
                == Some("/")
        }
    }

    /// An hour before now, and a bit more.
    fn over_an_hour_ago() -> i64 {
        Utc::now().timestamp() - SESSION_EXTEND_INTERVAL - 60
    }

    #[test]
    fn test_needs_extension() {
        let now = 1_766_000_000;
        assert!(needs_extension(None, now));
        assert!(!needs_extension(Some(now), now));
        assert!(!needs_extension(
            Some(now - SESSION_EXTEND_INTERVAL + 1),
            now
        ));
        assert!(needs_extension(Some(now - SESSION_EXTEND_INTERVAL), now));
        assert!(needs_extension(
            Some(now - 10 * SESSION_EXTEND_INTERVAL),
            now
        ));
        // a time ahead of now (the clock went back) is replaced
        assert!(needs_extension(Some(now + 60), now));
    }

    /// Many requests inside an hour write the session once, and the user stays logged in.
    #[tokio::test]
    async fn test_session_written_at_most_once_an_hour() {
        let app = App::new().await;
        let session = app.log_in(None).await;
        let before = app.writes().await;
        for _ in 0..10 {
            for uri in ["/privacy_policy", "/auth/log_in", "/static/index.css"] {
                let status = app.get(uri, Some(session)).await.status;
                assert!(!status.is_server_error(), "{uri}: {status}");
            }
        }
        assert!(app.logged_in(session).await);
        assert_eq!(app.writes().await - before, 1);
    }

    /// A session last extended over an hour ago is extended once, cookie and row.
    #[tokio::test]
    async fn test_old_session_extended_once() {
        let app = App::new().await;
        let session = app.log_in(Some(over_an_hour_ago())).await;
        let before = app.writes().await;
        let started = Utc::now().timestamp();

        let response = app.get("/privacy_policy", Some(session)).await;
        assert_eq!(response.status, StatusCode::OK);
        assert_eq!(response.cookie, Some(format!("id={session}")));
        for _ in 0..5 {
            let response = app.get("/privacy_policy", Some(session)).await;
            assert_eq!(response.cookie, None);
        }
        assert_eq!(app.writes().await - before, 1);

        let record = app.store.load(&session).await.unwrap().unwrap();
        let last_extended: i64 =
            serde_json::from_value(record.data[SESSION_LAST_EXTENDED_KEY].clone()).unwrap();
        assert!(last_extended >= started);
        let full_window = time::Duration::hours(SESSION_INACTIVITY_WINDOW);
        assert!(
            record.expiry_date
                > OffsetDateTime::now_utc() + full_window - time::Duration::minutes(1)
        );
        assert!(app.logged_in(session).await);
    }

    /// Static files skip the session layers: even a session due for extension isn't written.
    #[tokio::test]
    async fn test_static_files_skip_the_session() {
        let app = App::new().await;
        let session = app.log_in(Some(over_an_hour_ago())).await;
        let before = app.writes().await;
        // in tests the static files are the repo's own (`static_files::STATIC_DIR`)
        let response = app.get("/static/index.css", Some(session)).await;
        assert_eq!(response.status, StatusCode::OK);
        assert_eq!(response.cookie, None);
        assert_eq!(app.writes().await - before, 0);
        // a page is extended
        app.get("/privacy_policy", Some(session)).await;
        assert_eq!(app.writes().await - before, 1);
    }

    /// A signed-in user's static file, linked as the pages link it: cached for a year,
    /// no cookie set and no session row written, even for a session due for extension
    /// (#37's cache headers on #36's static files outside the session layers).
    #[tokio::test]
    async fn test_static_file_cached_without_touching_the_session() {
        let app = App::new().await;
        let session = app.log_in(Some(over_an_hour_ago())).await;
        let before = app.writes().await;
        let url = crate::static_files::static_url("index.css".to_owned());
        assert!(url.starts_with("/static/index.css?v="), "{url}");

        let response = app.get(&url, Some(session)).await;
        assert_eq!(response.status, StatusCode::OK);
        assert_eq!(
            response.cache_control.as_deref(),
            Some("private, max-age=31536000, immutable")
        );
        assert_eq!(response.cookie, None);
        assert_eq!(app.writes().await - before, 0);

        // a visitor without a cookie gets the same file, for any cache
        let response = app.get(&url, None).await;
        assert_eq!(response.status, StatusCode::OK);
        assert_eq!(
            response.cache_control.as_deref(),
            Some("public, max-age=31536000, immutable")
        );
        assert_eq!(response.cookie, None);

        // a page in the same session still extends it: the session layers still work
        let response = app.get("/privacy_policy", Some(session)).await;
        assert_eq!(response.cookie, Some(format!("id={session}")));
        assert_eq!(app.writes().await - before, 1);
    }

    /// A visitor who isn't logged in gets no session row and no cookie, until they start
    /// signing in: the sign-in keeps the OAuth state it sends to VATSIM in a session.
    #[tokio::test]
    async fn test_no_session_for_visitors() {
        let app = App::new().await;
        for uri in ["/privacy_policy", "/static/index.css"] {
            assert_eq!(app.get(uri, None).await.cookie, None, "{uri}");
        }
        assert_eq!(app.writes().await, 0);

        let response = app.get("/auth/log_in", None).await;
        assert_eq!(response.status, StatusCode::SEE_OTHER);
        assert!(response.cookie.is_some());
        assert_eq!(app.writes().await, 1);
        assert_eq!(app.session_rows().await, 1);
    }

    /// Logging out isn't undone when the session was due for extension.
    #[tokio::test]
    async fn test_log_out_not_written_back() {
        let app = App::new().await;
        let session = app.log_in(Some(over_an_hour_ago())).await;
        let response = app.post("/auth/logout", Some(session)).await;
        assert_eq!(response.location.as_deref(), Some("/"));
        let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM tower_sessions")
            .fetch_one(&app.db)
            .await
            .unwrap();
        assert_eq!(rows, 0);
        assert!(!app.logged_in(session).await);
    }

    /// Logging out sticks when the roster refresh changed the session before the handler,
    /// whether the session was extended a minute ago or is due for extension.
    #[tokio::test]
    async fn test_log_out_sticks_after_a_roster_refresh() {
        for last_extended in [Utc::now().timestamp() - 60, over_an_hour_ago()] {
            let app = App::new().await;
            app.put_on_roster().await;
            let session = app.log_in(Some(last_extended)).await;
            let response = app.post("/auth/logout", Some(session)).await;
            assert_eq!(response.location.as_deref(), Some("/"));
            assert_eq!(app.session_rows().await, 0, "{last_extended}");
            assert!(!app.logged_in(session).await, "{last_extended}");
        }
    }

    /// Logging out is a POST: a link to it (a GET) gets 405 and leaves the user logged in.
    #[tokio::test]
    async fn test_log_out_link_does_nothing() {
        let app = App::new().await;
        let session = app.log_in(Some(Utc::now().timestamp() - 60)).await;
        let response = app.get("/auth/logout", Some(session)).await;
        assert_eq!(response.status, StatusCode::METHOD_NOT_ALLOWED);
        assert!(app.logged_in(session).await);
        assert_eq!(app.session_rows().await, 1);
    }

    /// The roster status is refreshed on every request, not only when the session is
    /// extended, and written only when it changed.
    #[tokio::test]
    async fn test_roster_refresh_between_extensions() {
        let app = App::new().await;
        app.put_on_roster().await;
        let session = app.log_in(Some(Utc::now().timestamp() - 60)).await;
        let before = app.writes().await;
        for _ in 0..5 {
            let status = app.get("/privacy_policy", Some(session)).await.status;
            assert_eq!(status, StatusCode::OK);
        }
        assert_eq!(app.writes().await - before, 1);
        assert!(app.stored_on_roster(session).await);
    }

    /// Static files skip the roster refresh as well as the extension: no cookie and no
    /// write, even for a session both would change. A page then does both in one write.
    #[tokio::test]
    async fn test_static_files_skip_the_roster_refresh() {
        let app = App::new().await;
        app.put_on_roster().await;
        let session = app.log_in(Some(over_an_hour_ago())).await;
        let before = app.writes().await;
        for _ in 0..5 {
            let response = app.get("/static/index.css", Some(session)).await;
            assert_eq!(response.cookie, None);
        }
        assert_eq!(app.writes().await - before, 0);
        assert!(!app.stored_on_roster(session).await);

        let response = app.get("/privacy_policy", Some(session)).await;
        assert_eq!(response.cookie, Some(format!("id={session}")));
        assert_eq!(app.writes().await - before, 1);
        assert!(app.stored_on_roster(session).await);
    }
}

#[cfg(test)]
mod asset_access_tests {
    //! `asset_access` only tracks `/assets/` paths, and no path makes it panic.

    use super::*;
    use crate::endpoints::auth::tests::TestApp;
    use axum::{
        Router,
        body::Body,
        http::{self, StatusCode, header},
    };
    use std::time::Duration;
    use tower::ServiceExt;
    use tower_sessions::SessionManagerLayer;
    use tower_sessions_sqlx_store::SqliteStore;

    /// A CID for the signed-in test controller.
    const CID: u32 = 9_990_043;

    /// Text from the 404 page's body.
    const NOT_FOUND_TEXT: &str = "That page couldn";

    /// Only a name under `/assets/` is an asset; nothing panics, whatever the path.
    #[test]
    fn test_asset_file_name() {
        for path in [
            "/404",
            "/a",
            "/assets",
            "/assets/",
            "/static",
            "/%ff",
            "/%E2%82%AC",
            "",
            "/",
            "//",
            "/€uro",
            "/ünï",
        ] {
            assert_eq!(asset_file_name(path), None, "{path:?}");
        }
        assert_eq!(asset_file_name("/assets/x"), Some("x"));
        assert_eq!(
            asset_file_name("/assets/%C3%A9t%C3%A9.pdf"),
            Some("%C3%A9t%C3%A9.pdf")
        );
        assert_eq!(asset_file_name("/assets/€.pdf"), Some("€.pdf"));
    }

    /// The site's own router on an empty in-memory DB, and its session store.
    async fn site() -> (Arc<AppState>, SqliteStore, Router) {
        let state = TestApp::new(true).await.state;
        let store = SqliteStore::new(state.db.clone());
        store.migrate().await.unwrap();
        let router = crate::load_router(SessionManagerLayer::new(store.clone()), &state)
            .with_state(state.clone());
        (state, store, router)
    }

    /// A session cookie signed in as the test controller.
    async fn sign_in(store: &SqliteStore) -> String {
        let session = Session::new(None, Arc::new(store.clone()), None);
        let user_info = UserInfo::new(CID, "Test".into(), "Controller".into(), &None);
        session
            .insert(SESSION_USER_INFO_KEY, user_info)
            .await
            .unwrap();
        session.save().await.unwrap();
        format!("id={}", session.id().unwrap())
    }

    /// GET the path; a panic in the app fails the test.
    async fn get(router: &Router, path: &str, cookie: Option<&str>) -> (StatusCode, String) {
        let mut request = http::Request::builder().uri(path);
        if let Some(cookie) = cookie {
            request = request.header(header::COOKIE, cookie);
        }
        let response = router
            .clone()
            .oneshot(request.body(Body::empty()).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        (status, String::from_utf8_lossy(&body).into_owned())
    }

    /// AC1, AC3: short, odd and multi-byte paths don't panic, unknown paths get the 404
    /// page, and the same router serves a normal page afterwards.
    #[tokio::test]
    async fn test_short_paths_do_not_crash_the_site() {
        let (_state, store, router) = site().await;
        let signed_in = sign_in(&store).await;
        for cookie in [None, Some(signed_in.as_str())] {
            for path in ["/404", "/a", "/%ff", "/%E2%82%AC", "//"] {
                let (status, body) = get(&router, path, cookie).await;
                assert_eq!(status, StatusCode::NOT_FOUND, "{path} {cookie:?}");
                assert!(body.contains(NOT_FOUND_TEXT), "{path} {cookie:?}");
            }
            // not 5xx; observed, anonymous and signed in: the `/assets` paths 404 (ServeDir
            // finds no `assets` directory in the crate's directory) and `/static` is 200
            // (in tests it serves the repo's `static/`, whose `index.html` it returns)
            for path in [
                "/assets",
                "/assets/",
                "/assets/x",
                "/assets/%C3%A9t%C3%A9.pdf",
                "/assets//",
                "/static",
            ] {
                let (status, _) = get(&router, path, cookie).await;
                assert!(!status.is_server_error(), "{path} {cookie:?}: {status}");
            }
            let (status, _) = get(&router, "/privacy_policy", cookie).await;
            assert_eq!(status, StatusCode::OK, "{cookie:?}");
        }
    }

    /// The SOP access rows, as (cid, resource id).
    async fn sop_access(db: &sqlx::SqlitePool) -> Vec<(u32, u32)> {
        sqlx::query_as("SELECT cid, resource_id FROM sop_access ORDER BY id")
            .fetch_all(db)
            .await
            .unwrap()
    }

    /// A resource with this file name; its id.
    async fn add_resource(db: &sqlx::SqlitePool, file_name: &str) -> u32 {
        sqlx::query_scalar(
            "INSERT INTO resource (category, name, file_name, updated) VALUES ('SOPs', 'Test', $1, $2) RETURNING id",
        )
        .bind(file_name)
        .bind(Utc::now())
        .fetch_one(db)
        .await
        .unwrap()
    }

    /// AC2: a signed-in controller opening an asset is tracked; other paths aren't.
    #[tokio::test]
    async fn test_asset_access_is_tracked() {
        let (state, store, router) = site().await;
        sqlx::query(
            "INSERT INTO controller (cid, first_name, last_name) VALUES ($1, 'Test', 'Controller')",
        )
        .bind(CID)
        .execute(&state.db)
        .await
        .unwrap();
        let sop = add_resource(&state.db, "sop.pdf").await;
        // what the old `path[8..]` made of `/feedback` and `/assets/`
        add_resource(&state.db, "k").await;
        add_resource(&state.db, "").await;
        let cookie = sign_in(&store).await;

        for path in ["/404", "/feedback", "/assets/"] {
            get(&router, path, Some(&cookie)).await;
        }
        get(&router, "/assets/sop.pdf", Some(&cookie)).await;

        // the middleware writes from a spawned task: wait up to 2 s for it
        for _ in 0..40 {
            if !sop_access(&state.db).await.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        // and a little longer, for anything the earlier requests spawned
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(sop_access(&state.db).await, vec![(CID, sop)]);
    }
}
