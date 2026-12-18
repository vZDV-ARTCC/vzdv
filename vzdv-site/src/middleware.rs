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
