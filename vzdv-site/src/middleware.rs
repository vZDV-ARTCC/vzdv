//! App middleware functions.

use crate::shared::{AppState, SESSION_USER_INFO_KEY, UserInfo};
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
/// same amount each time the user visits any page on the site.
///
/// This does touch the DB, which I don't love.
pub async fn extend_session(session: Session, request: Request, next: Next) -> Response {
    session.set_expiry(Some(Expiry::OnInactivity(time::Duration::hours(
        SESSION_INACTIVITY_WINDOW,
    ))));
    next.run(request).await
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
            // not 5xx; observed: all 404, anonymous and signed in (ServeDir finds no
            // `assets` or `static` directory in the crate's directory)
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
