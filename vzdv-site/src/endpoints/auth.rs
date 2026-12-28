//! HTTP endpoints for logging in and out.

use crate::{
    flashed_messages::{MessageLevel, push_flashed_message},
    oauth_state::{VATSIM_STATE_KEY, issue_state, take_and_check_state},
    shared::{AppError, AppState, SESSION_USER_INFO_KEY, UserInfo, record_log},
};
use axum::{
    Router,
    extract::{Query, State},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
};
use log::{debug, warn};
use minijinja::context;
use std::sync::Arc;
use tower_sessions::Session;
use vzdv::{
    config::Config,
    sql::{self, Controller},
    vatsim::{AuthCallback, code_to_tokens, get_user_info, oauth_redirect_start},
};

/// Login page.
///
/// Doesn't actually have a template to render; the user is immediately redirected to
/// either the homepage if they're already logged in, or the VATSIM OAuth page to start
/// their login flow.
async fn page_auth_login(
    State(state): State<Arc<AppState>>,
    session: Session,
) -> Result<Redirect, AppError> {
    // if already logged in, just redirect to homepage
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    if let Some(user_info) = user_info {
        debug!("Already logged-in user {} hit login page", user_info.cid);
        return Ok(Redirect::to("/"));
    }
    let oauth_state = issue_state(&session, VATSIM_STATE_KEY).await?;
    let redirect_url = oauth_redirect_start(&state.config, &oauth_state);
    Ok(Redirect::to(&redirect_url))
}

/// Shown when a sign-in callback doesn't carry the state this session was given.
const SIGN_IN_STATE_ERROR: &str = "Sign-in failed: the sign-in was not started from this browser or has expired. Please sign in again.";

/// Auth callback.
///
/// The user is redirected here from VATSIM OAuth providing, in
/// the URL, a code to use in getting an access token for them.
///
/// The `state` in the URL has to be the one this session was given when its sign-in
/// started; otherwise the code isn't used and nobody is signed in. A session that was
/// already signed in stays as it was.
async fn page_auth_callback(
    query: Query<AuthCallback>,
    State(state): State<Arc<AppState>>,
    session: Session,
) -> Result<Response, AppError> {
    if !take_and_check_state(&session, VATSIM_STATE_KEY, query.state.as_deref()).await? {
        warn!("Sign-in callback without the state its session was given; nobody signed in");
        push_flashed_message(session, MessageLevel::Error, SIGN_IN_STATE_ERROR).await?;
        return Ok(Redirect::to("/").into_response());
    }
    let token_data = code_to_tokens(&query.code, &state.config)
        .await
        .map_err(|err| AppError::GenericFallback("getting auth token from code", err))?;
    let session_user_info = get_user_info(&token_data.access_token, &state.config)
        .await
        .map_err(|err| AppError::GenericFallback("getting auth user info", err))?;
    let db_user_info: Option<Controller> = sqlx::query_as(sql::GET_CONTROLLER_BY_CID)
        .bind(&session_user_info.data.cid)
        .fetch_optional(&state.db)
        .await?;
    let to_session = UserInfo::new(
        session_user_info.data.cid.parse()?,
        session_user_info.data.personal.name_first,
        session_user_info.data.personal.name_last,
        &db_user_info,
    );
    session
        .insert(SESSION_USER_INFO_KEY, to_session.clone())
        .await?;
    // a new session id at sign-in: an id handed out before it no longer opens anything
    session.cycle_id().await?;
    sqlx::query(sql::UPSERT_USER_LOGIN)
        .bind(to_session.cid)
        .bind(&to_session.first_name)
        .bind(&to_session.last_name)
        .bind(&session_user_info.data.personal.email)
        .bind(session_user_info.data.vatsim.rating.id)
        .execute(&state.db)
        .await?;

    record_log(
        format!("Completed log in for {}", session_user_info.data.cid),
        &state.db,
        true,
    )
    .await?;
    let template = state.templates.get_template("auth/login_complete.jinja")?;
    let rendered = template.render(context! { user_info => to_session })?;
    Ok(Html(rendered).into_response())
}

/// Clear session and redirect to homepage.
///
/// A POST, from the button in the user menu: a link elsewhere can't sign anyone out.
///
/// `flush` empties the session as well as deleting its row. `delete` alone leaves the
/// loaded data in place, so a session that something marked modified earlier in the
/// request (the roster refresh in `extend_session`) would be saved again afterwards,
/// and the user would stay logged in.
async fn page_auth_logout(session: Session) -> Result<Redirect, AppError> {
    // don't need to check if there's something here
    session.flush().await?;
    Ok(Redirect::to("/"))
}

/// This file's routes and templates.
///
/// Adds the dev login routes only in a build with the `dev-login` feature
/// whose config turns it on.
pub fn router(config: &Config) -> Router<Arc<AppState>> {
    let router = Router::new()
        .route("/auth/log_in", get(page_auth_login))
        .route("/auth/logout", post(page_auth_logout))
        .route("/auth/callback", get(page_auth_callback));

    #[cfg(feature = "dev-login")]
    let router = if config.dev_login.enabled {
        router.merge(super::dev_login::router())
    } else {
        router
    };
    // without the feature, the dev login code isn't in the build at all
    #[cfg(not(feature = "dev-login"))]
    let _ = config;

    router
}

#[cfg(test)]
pub(crate) mod tests {
    //! Requests go through the auth router itself. These routers have no fallback
    //! page, so a route that doesn't exist is a bare 404.

    use super::*;
    use axum::{
        Json,
        body::Body,
        http::{Request, StatusCode, header},
    };
    use mini_moka::sync::Cache;
    use sqlx::{Executor, sqlite::SqlitePoolOptions};
    use std::collections::HashMap;
    use tower::ServiceExt;
    use tower_sessions::SessionManagerLayer;
    use tower_sessions_sqlx_store::SqliteStore;
    use vzdv::splits::SectorsConfig;

    /// Where VATSIM requests go in these tests: nothing listens there, so any would fail.
    const NO_VATSIM: &str = "http://127.0.0.1:9/";

    /// The site's `hosted_domain` in these tests, and the `Origin` its pages send.
    pub(crate) const SITE: &str = "http://localhost:3000";

    /// The auth router on an empty in-memory DB.
    pub(crate) struct TestApp {
        pub(crate) state: Arc<AppState>,
        router: Router,
    }

    pub(crate) struct TestResponse {
        pub(crate) status: StatusCode,
        pub(crate) location: Option<String>,
        /// The session cookie, if the response set one.
        pub(crate) cookie: Option<String>,
        pub(crate) body: String,
    }

    /// Who the session is signed in as.
    async fn whoami(session: Session) -> Result<Json<Option<UserInfo>>, AppError> {
        Ok(Json(session.get(SESSION_USER_INFO_KEY).await?))
    }

    /// The session's flashed messages, which this takes as a page showing them would.
    async fn flashed(
        session: Session,
    ) -> Result<Json<Vec<crate::flashed_messages::FlashedMessage>>, AppError> {
        Ok(Json(
            crate::flashed_messages::drain_flashed_messages(session).await?,
        ))
    }

    /// The session's pending Discord link state, as the Discord page would issue it.
    /// That page only shows its link to a user who hasn't linked an account yet.
    async fn discord_state(session: Session) -> Result<String, AppError> {
        crate::oauth_state::issue_state(&session, crate::oauth_state::DISCORD_STATE_KEY).await
    }

    impl TestApp {
        /// The app, with the config's `[dev_login] enabled` set as given.
        pub(crate) async fn new(dev_login_enabled: bool) -> Self {
            Self::with_vatsim(dev_login_enabled, NO_VATSIM).await
        }

        /// The app, with VATSIM's OAuth at `vatsim_oauth_base`.
        pub(crate) async fn with_vatsim(dev_login_enabled: bool, vatsim_oauth_base: &str) -> Self {
            let db = SqlitePoolOptions::new()
                .max_connections(1)
                .connect("sqlite::memory:")
                .await
                .unwrap();
            db.execute(sql::CREATE_TABLES).await.unwrap();
            let sessions = SqliteStore::new(db.clone());
            sessions.migrate().await.unwrap();

            let mut config = Config::default();
            config.hosted_domain = SITE.to_string();
            config.vatsim.oauth_url_base = vatsim_oauth_base.to_string();
            config.dev_login.enabled = dev_login_enabled;
            let mut templates = crate::load_templates().unwrap();
            // tests run in the crate's directory, not the repo's
            templates.set_loader(minijinja::path_loader(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/templates"
            )));
            crate::set_up_dev_login(&config, &mut templates);

            let state = Arc::new(AppState {
                config,
                sectors_config: SectorsConfig {
                    frequencies: HashMap::new(),
                    areas: HashMap::new(),
                },
                // these tests don't use the IDS
                ids_config: vzdv::config::ConfigIDS::default(),
                ids_documents: Default::default(),
                runways: std::collections::BTreeMap::new(),
                ids_cache: crate::endpoints::ids::IdsCache::default(),
                ids_lookups: crate::endpoints::ids_lookup::LookupCache::default(),
                vatis_keys: crate::vatis_jwt::VatisKeys::default(),
                weather_warnings: Default::default(),
                route_checker: Default::default(),
                navdata: None,
                db,
                templates,
                cache: Cache::new(30),
            });
            let router = router(&state.config)
                .merge(crate::endpoints::user::router())
                .route("/test/whoami", get(whoami))
                .route("/test/flashed", get(flashed))
                .route("/test/discord_state", get(discord_state))
                .layer(SessionManagerLayer::new(sessions))
                .with_state(state.clone());
            Self { state, router }
        }

        pub(crate) async fn get(&self, uri: &str, cookie: Option<&str>) -> TestResponse {
            self.send("GET", uri, cookie, None).await
        }

        pub(crate) async fn post(
            &self,
            uri: &str,
            cookie: Option<&str>,
            form: &str,
        ) -> TestResponse {
            self.send("POST", uri, cookie, Some(form)).await
        }

        async fn send(
            &self,
            method: &str,
            uri: &str,
            cookie: Option<&str>,
            form: Option<&str>,
        ) -> TestResponse {
            let mut request = Request::builder().method(method).uri(uri);
            if let Some(cookie) = cookie {
                request = request.header(header::COOKIE, cookie);
            }
            let body = match form {
                Some(form) => {
                    request =
                        request.header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
                    Body::from(form.to_owned())
                }
                None => Body::empty(),
            };
            let response = self
                .router
                .clone()
                .oneshot(request.body(body).unwrap())
                .await
                .unwrap();
            let header_value = |name| {
                response
                    .headers()
                    .get(name)
                    .map(|v| v.to_str().unwrap().to_owned())
            };
            let location = header_value(header::LOCATION);
            let cookie = header_value(header::SET_COOKIE)
                .map(|c| c.split(';').next().unwrap_or_default().to_owned());
            let status = response.status();
            let body = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            TestResponse {
                status,
                location,
                cookie,
                body: String::from_utf8(body.to_vec()).unwrap(),
            }
        }
    }

    /// None of the dev login routes exist, and asking for them changes nothing.
    async fn assert_no_dev_login(app: &TestApp) {
        for (method, uri) in [
            ("GET", "/auth/dev"),
            ("POST", "/auth/dev/sign_in"),
            ("POST", "/auth/dev/create"),
        ] {
            let response = if method == "GET" {
                app.get(uri, None).await
            } else {
                app.post(
                    uri,
                    None,
                    "cid=9990001&first_name=Test&last_name=Controller&rating=5&home_facility=ZDV&on_roster=on&role_ATM=on",
                )
                .await
            };
            assert_eq!(response.status, StatusCode::NOT_FOUND, "{method} {uri}");
            assert!(response.body.is_empty(), "{method} {uri}");
            assert!(response.cookie.is_none(), "{method} {uri}");
        }
        let controllers: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM controller")
            .fetch_one(&app.state.db)
            .await
            .unwrap();
        assert_eq!(controllers, 0);
    }

    /// The VATSIM login still sends the user to VATSIM.
    async fn assert_vatsim_login(app: &TestApp) {
        let response = app.get("/auth/log_in", None).await;
        assert_eq!(response.status, StatusCode::SEE_OTHER);
        let location = response.location.unwrap();
        assert!(
            location.starts_with(&format!("{NO_VATSIM}oauth/authorize?")),
            "{location}"
        );
    }

    /// AC1: without the `dev-login` feature, there's no dev login whatever the config says.
    #[cfg(not(feature = "dev-login"))]
    #[tokio::test]
    async fn test_no_dev_login_without_the_feature() {
        let app = TestApp::new(true).await;
        assert_no_dev_login(&app).await;
        assert_vatsim_login(&app).await;
    }

    /// AC2: with the feature but without the config key, dev login is off.
    #[cfg(feature = "dev-login")]
    #[tokio::test]
    async fn test_no_dev_login_when_the_config_is_off() {
        let app = TestApp::new(false).await;
        assert_no_dev_login(&app).await;
        assert_vatsim_login(&app).await;
    }

    /// With the feature and the config key, the VATSIM login is still there too.
    #[cfg(feature = "dev-login")]
    #[tokio::test]
    async fn test_vatsim_login_with_dev_login_on() {
        let app = TestApp::new(true).await;
        assert_vatsim_login(&app).await;
    }
}
