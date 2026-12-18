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

/// Middleware to record a logged-in user accessing an asset static endpoint.
///
/// This middleware updates the database (in a Tokio task) with the date of the user
/// opening the resource's file.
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
    let path = {
        // just Rust doing Rust things ...
        let uri = request.uri().clone();
        let path = uri.path();
        let path = &path[8..path.len()];
        path.to_string()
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
/// This runs after the handler, so a session the handler ended (logging out) is not
/// written back, and one it started is saved once. A request without a session
/// (a visitor who isn't logged in) writes nothing.
///
/// Before the handler, it refreshes the user's roster status in the session, which
/// writes the session only when that status changed.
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
    use crate::endpoints::auth::tests::TestApp;
    use axum::{
        Router,
        body::Body,
        http::{Request, StatusCode, header},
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

        /// The session of a logged-in user, last extended at `last_extended`.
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
            let mut request = Request::builder().uri(uri);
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

    /// A visitor who isn't logged in gets no session row and no cookie.
    #[tokio::test]
    async fn test_no_session_for_visitors() {
        let app = App::new().await;
        for uri in ["/privacy_policy", "/auth/log_in", "/static/index.css"] {
            assert_eq!(app.get(uri, None).await.cookie, None, "{uri}");
        }
        assert_eq!(app.writes().await, 0);
    }

    /// Logging out isn't undone when the session was due for extension.
    #[tokio::test]
    async fn test_log_out_not_written_back() {
        let app = App::new().await;
        let session = app.log_in(Some(over_an_hour_ago())).await;
        let response = app.get("/auth/logout", Some(session)).await;
        assert_eq!(response.location.as_deref(), Some("/"));
        let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM tower_sessions")
            .fetch_one(&app.db)
            .await
            .unwrap();
        assert_eq!(rows, 0);
        assert!(!app.logged_in(session).await);
    }
}
