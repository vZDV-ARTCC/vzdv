//! Signing in without VATSIM, for local development.
//!
//! Compiled only with the `dev-login` feature, and routed only when the config has
//! `[dev_login] enabled = true`. Anyone who can reach these pages can sign in as any
//! controller, so this must never run in production: an optimized build with the
//! feature refuses to compile (see `main.rs`).
//!
//! Nothing here makes a request to VATSIM, VATUSA or Discord. Signing out is the
//! usual `/auth/logout`.

use crate::{
    flashed_messages::{MessageLevel, drain_flashed_messages, push_flashed_message},
    shared::{AppError, AppState, SESSION_USER_INFO_KEY, UserInfo, record_log},
};
use axum::{
    Form, Router,
    extract::{Query, State},
    response::{Html, Redirect},
    routing::{get, post},
};
use chrono::Utc;
use minijinja::context;
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, sync::Arc};
use tower_sessions::Session;
use vzdv::{
    ControllerRating, StaffPosition, generate_operating_initials_for, retrieve_all_in_use_ois,
    sql::{self, Controller},
};

/// Staff roles a test controller can be given.
const STAFF_ROLES: [StaffPosition; 12] = [
    StaffPosition::ATM,
    StaffPosition::DATM,
    StaffPosition::TA,
    StaffPosition::FE,
    StaffPosition::EC,
    StaffPosition::WM,
    StaffPosition::ATA,
    StaffPosition::AFE,
    StaffPosition::AEC,
    StaffPosition::AWM,
    StaffPosition::INS,
    StaffPosition::MTR,
];

#[derive(Debug, Deserialize)]
struct DevLoginQuery {
    /// Prefill for the create form, after trying to sign in with a CID that isn't in the DB.
    cid: Option<u32>,
}

/// A controller in the dev login page's list.
#[derive(Debug, Serialize)]
struct ControllerRow {
    cid: u32,
    name: String,
    rating: &'static str,
    is_on_roster: bool,
    home_facility: String,
    roles: Vec<String>,
}

impl From<Controller> for ControllerRow {
    fn from(controller: Controller) -> Self {
        Self {
            cid: controller.cid,
            name: format!("{} {}", controller.first_name, controller.last_name),
            rating: ControllerRating::try_from(controller.rating)
                .map(|r| r.as_str())
                .unwrap_or("OBS"),
            is_on_roster: controller.is_on_roster,
            home_facility: controller.home_facility,
            roles: controller
                .roles
                .split_terminator(',')
                .map(str::to_owned)
                .collect(),
        }
    }
}

/// The dev login page: every controller in the DB to sign in as, signing in by
/// CID, and a form to create a test controller.
async fn page_dev_login(
    State(state): State<Arc<AppState>>,
    session: Session,
    Query(query): Query<DevLoginQuery>,
) -> Result<Html<String>, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    let flashed_messages = drain_flashed_messages(session).await?;
    let mut controllers: Vec<Controller> = sqlx::query_as(sql::GET_ALL_CONTROLLERS)
        .fetch_all(&state.db)
        .await?;
    // on the roster first, then by name
    controllers.sort_by_cached_key(|c| {
        (
            !c.is_on_roster,
            c.first_name.to_lowercase(),
            c.last_name.to_lowercase(),
            c.cid,
        )
    });
    let controllers: Vec<ControllerRow> = controllers.into_iter().map(Into::into).collect();
    let staff_roles: Vec<_> = STAFF_ROLES.iter().map(StaffPosition::as_str).collect();
    let ratings: Vec<(i8, &str)> = (1..=12)
        .filter_map(|id| {
            ControllerRating::try_from(id)
                .ok()
                .map(|r| (id, r.as_str()))
        })
        .collect();
    let template = state.templates.get_template("auth/dev_login.jinja")?;
    let rendered = template.render(context! {
        user_info,
        flashed_messages,
        controllers,
        staff_roles,
        ratings,
        prefill_cid => query.cid,
    })?;
    Ok(Html(rendered))
}

/// Put the controller in the session as the VATSIM login would, without touching their row.
async fn sign_in_as(
    state: &AppState,
    session: &Session,
    controller: Controller,
) -> Result<Redirect, AppError> {
    let cid = controller.cid;
    let user_info = UserInfo::new(
        cid,
        controller.first_name.clone(),
        controller.last_name.clone(),
        &Some(controller),
    );
    session.insert(SESSION_USER_INFO_KEY, user_info).await?;
    // a new session id at sign-in, as the VATSIM sign-in does
    session.cycle_id().await?;
    record_log(format!("Dev login as {cid}"), &state.db, true).await?;
    Ok(Redirect::to("/"))
}

#[derive(Debug, Deserialize)]
struct SignInForm {
    cid: String,
}

/// Sign in as the controller with this CID, or offer to create a test controller with it.
async fn post_sign_in(
    State(state): State<Arc<AppState>>,
    session: Session,
    Form(form): Form<SignInForm>,
) -> Result<Redirect, AppError> {
    let Ok(cid) = form.cid.trim().parse::<u32>() else {
        push_flashed_message(session, MessageLevel::Error, "A CID is a number.").await?;
        return Ok(Redirect::to("/auth/dev"));
    };
    let controller: Option<Controller> = sqlx::query_as(sql::GET_CONTROLLER_BY_CID)
        .bind(cid)
        .fetch_optional(&state.db)
        .await?;
    match controller {
        Some(controller) => sign_in_as(&state, &session, controller).await,
        None => {
            push_flashed_message(
                session,
                MessageLevel::Info,
                &format!(
                    "No controller with CID {cid} is in the database. Create a test controller with it below."
                ),
            )
            .await?;
            Ok(Redirect::to(&format!("/auth/dev?cid={cid}#create")))
        }
    }
}

/// A test controller from the create form.
#[derive(Debug)]
struct NewController {
    cid: u32,
    first_name: String,
    last_name: String,
    rating: i8,
    home_facility: String,
    is_on_roster: bool,
    roles: Vec<&'static str>,
}

impl NewController {
    /// Read the create form, or say what's wrong with it.
    fn from_form(form: &HashMap<String, String>) -> Result<Self, &'static str> {
        let field = |name: &str| form.get(name).map(|v| v.trim()).unwrap_or_default();
        let cid = field("cid")
            .parse::<u32>()
            .ok()
            .filter(|cid| *cid > 0)
            .ok_or("A CID is a positive number.")?;
        let (first_name, last_name) = (field("first_name"), field("last_name"));
        if first_name.is_empty() || last_name.is_empty() {
            return Err("A test controller needs a first and a last name.");
        }
        let rating = field("rating")
            .parse::<i8>()
            .ok()
            .filter(|rating| ControllerRating::try_from(*rating).is_ok())
            .ok_or("Pick a rating.")?;
        let home_facility = field("home_facility").to_uppercase();
        if home_facility.is_empty() {
            return Err("A test controller needs a home facility: ZDV, or another for a visitor.");
        }
        Ok(Self {
            cid,
            first_name: first_name.to_owned(),
            last_name: last_name.to_owned(),
            rating,
            home_facility,
            is_on_roster: form.contains_key("on_roster"),
            roles: STAFF_ROLES
                .iter()
                .map(StaffPosition::as_str)
                .filter(|role| form.contains_key(&format!("role_{role}")))
                .collect(),
        })
    }
}

/// Create a test controller with a CID that isn't in the DB yet, and sign in as them.
///
/// Never changes an existing controller: a CID that's taken is refused.
async fn post_create(
    State(state): State<Arc<AppState>>,
    session: Session,
    Form(form): Form<HashMap<String, String>>,
) -> Result<Redirect, AppError> {
    let new = match NewController::from_form(&form) {
        Ok(new) => new,
        Err(message) => {
            push_flashed_message(session, MessageLevel::Error, message).await?;
            return Ok(Redirect::to("/auth/dev#create"));
        }
    };
    let existing: Option<Controller> = sqlx::query_as(sql::GET_CONTROLLER_BY_CID)
        .bind(new.cid)
        .fetch_optional(&state.db)
        .await?;
    if let Some(existing) = existing {
        push_flashed_message(
            session,
            MessageLevel::Error,
            &format!(
                "CID {} is already in the database as {} {}, so nothing was created or changed. Sign in as them from the list instead.",
                existing.cid, existing.first_name, existing.last_name
            ),
        )
        .await?;
        return Ok(Redirect::to("/auth/dev"));
    }

    // like the roster sync, give controllers on the roster their operating initials
    let operating_initials = if new.is_on_roster {
        let in_use = retrieve_all_in_use_ois(&state.db)
            .await
            .map_err(|e| AppError::GenericFallback("reading operating initials in use", e))?;
        let ois = generate_operating_initials_for(&in_use, &new.first_name, &new.last_name)
            .map_err(|e| AppError::GenericFallback("generating operating initials", e))?;
        Some(ois)
    } else {
        None
    };
    sqlx::query(sql::INSERT_CONTROLLER)
        .bind(new.cid)
        .bind(&new.first_name)
        .bind(&new.last_name)
        // no email address, so nothing can mail a test controller
        .bind("")
        .bind(&operating_initials)
        .bind(new.rating)
        .bind(&new.home_facility)
        .bind(new.is_on_roster)
        .bind(new.is_on_roster.then(Utc::now))
        .bind(new.roles.join(","))
        .execute(&state.db)
        .await?;
    record_log(
        format!("Dev login created test controller {}", new.cid),
        &state.db,
        true,
    )
    .await?;

    let controller: Controller = sqlx::query_as(sql::GET_CONTROLLER_BY_CID)
        .bind(new.cid)
        .fetch_one(&state.db)
        .await?;
    sign_in_as(&state, &session, controller).await
}

/// This file's routes and templates.
pub fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/auth/dev", get(page_dev_login))
        .route("/auth/dev/sign_in", post(post_sign_in))
        .route("/auth/dev/create", post(post_create))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::endpoints::auth::tests::TestApp;
    use axum::http::StatusCode;

    /// Who the session with this cookie is signed in as.
    async fn signed_in_as(app: &TestApp, cookie: &str) -> Option<UserInfo> {
        let response = app.get("/test/whoami", Some(cookie)).await;
        assert_eq!(response.status, StatusCode::OK);
        serde_json::from_str(&response.body).unwrap()
    }

    /// The controller's whole row, to compare before and after.
    async fn controller_row(app: &TestApp, cid: u32) -> Option<serde_json::Value> {
        let controller: Option<Controller> = sqlx::query_as(sql::GET_CONTROLLER_BY_CID)
            .bind(cid)
            .fetch_optional(&app.state.db)
            .await
            .unwrap();
        controller.map(|c| serde_json::to_value(c).unwrap())
    }

    async fn count(app: &TestApp, table: &str) -> i64 {
        sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {table}"))
            .fetch_one(&app.state.db)
            .await
            .unwrap()
    }

    /// A controller as the roster sync would have stored them.
    async fn seed(app: &TestApp, cid: u32, first_name: &str, last_name: &str, roles: &str) {
        sqlx::query(sql::INSERT_CONTROLLER)
            .bind(cid)
            .bind(first_name)
            .bind(last_name)
            .bind("seeded@example.invalid")
            .bind("SD")
            .bind(5)
            .bind("ZDV")
            .bind(true)
            .bind(Utc::now())
            .bind(roles)
            .execute(&app.state.db)
            .await
            .unwrap();
    }

    /// AC4: pick an existing controller, be signed in with their roles, then sign out.
    #[tokio::test]
    async fn test_sign_in_as_existing_controller() {
        let app = TestApp::new(true).await;
        seed(&app, 9990001, "Alex", "Atm", "ATM").await;
        seed(&app, 9990002, "Sam", "Student", "").await;

        let page = app.get("/auth/dev", None).await;
        assert_eq!(page.status, StatusCode::OK);
        assert!(page.body.contains("Alex Atm"));
        assert!(page.body.contains("9990001"));
        assert!(page.body.contains("Sam Student"));
        assert!(page.body.contains("Dev login mode"));

        let before = controller_row(&app, 9990001).await;
        let response = app.post("/auth/dev/sign_in", None, "cid=9990001").await;
        assert_eq!(response.status, StatusCode::SEE_OTHER);
        assert_eq!(response.location.as_deref(), Some("/"));
        let cookie = response.cookie.expect("a session cookie");
        let user = signed_in_as(&app, &cookie).await.expect("signed in");
        assert_eq!(user.cid, 9990001);
        assert_eq!(
            (user.first_name.as_str(), user.last_name.as_str()),
            ("Alex", "Atm")
        );
        assert!(user.is_home);
        assert!(user.is_some_staff);
        assert!(user.is_named_staff);
        assert!(user.is_training_staff);
        assert!(user.is_event_staff);
        assert!(user.is_admin);
        // signing in leaves the controller's row alone, and is in the audit log
        assert_eq!(controller_row(&app, 9990001).await, before);
        let message: String = sqlx::query_scalar("SELECT message FROM log")
            .fetch_one(&app.state.db)
            .await
            .unwrap();
        assert_eq!(message, "Dev login as 9990001");

        // signing out ends the session
        let response = app.post("/auth/logout", Some(&cookie), "").await;
        assert_eq!(response.status, StatusCode::SEE_OTHER);
        assert!(signed_in_as(&app, &cookie).await.is_none());
        assert_eq!(count(&app, "tower_sessions").await, 0);

        // a controller without roles gets no staff access
        let response = app.post("/auth/dev/sign_in", None, "cid=9990002").await;
        let user = signed_in_as(&app, &response.cookie.unwrap())
            .await
            .expect("signed in");
        assert_eq!(user.cid, 9990002);
        assert!(user.is_home);
        assert!(!user.is_some_staff);
        assert!(!user.is_named_staff);
        assert!(!user.is_training_staff);
        assert!(!user.is_event_staff);
        assert!(!user.is_admin);
    }

    /// A CID that isn't in the DB signs nobody in, and leads to the create form.
    #[tokio::test]
    async fn test_sign_in_with_unknown_cid_offers_to_create() {
        let app = TestApp::new(true).await;
        let response = app.post("/auth/dev/sign_in", None, "cid=9990099").await;
        assert_eq!(response.status, StatusCode::SEE_OTHER);
        assert_eq!(
            response.location.as_deref(),
            Some("/auth/dev?cid=9990099#create")
        );
        let cookie = response.cookie.expect("a session for the message");
        assert!(signed_in_as(&app, &cookie).await.is_none());
        assert_eq!(count(&app, "controller").await, 0);

        let page = app.get("/auth/dev?cid=9990099", Some(&cookie)).await;
        assert!(page.body.contains("No controller with CID 9990099"));
        assert!(page.body.contains(r#"value="9990099""#));
    }

    /// AC5: create test controllers with a chosen roster status and roles.
    #[tokio::test]
    async fn test_create_test_controller() {
        let app = TestApp::new(true).await;
        let response = app
            .post(
                "/auth/dev/create",
                None,
                "cid=9990003&first_name=Ines&last_name=Instructor&rating=8&home_facility=ZDV&on_roster=on&role_INS=on&role_MTR=on",
            )
            .await;
        assert_eq!(response.status, StatusCode::SEE_OTHER);
        assert_eq!(response.location.as_deref(), Some("/"));
        let user = signed_in_as(&app, &response.cookie.unwrap())
            .await
            .expect("signed in");
        assert_eq!(user.cid, 9990003);
        assert!(user.is_home);
        assert!(user.is_some_staff);
        assert!(user.is_training_staff);
        assert!(!user.is_named_staff);
        assert!(!user.is_admin);
        let row: Controller = sqlx::query_as(sql::GET_CONTROLLER_BY_CID)
            .bind(9990003)
            .fetch_one(&app.state.db)
            .await
            .unwrap();
        assert_eq!(
            (row.first_name.as_str(), row.last_name.as_str()),
            ("Ines", "Instructor")
        );
        assert_eq!(row.rating, 8);
        assert_eq!(row.home_facility, "ZDV");
        assert!(row.is_on_roster);
        assert_eq!(row.roles, "INS,MTR");
        assert_eq!(row.operating_initials.as_deref(), Some("II"));
        assert!(row.join_date.is_some());

        // a visitor off the roster, without roles
        let response = app
            .post(
                "/auth/dev/create",
                None,
                "cid=9990004&first_name=Vic&last_name=Visitor&rating=5&home_facility=zlc",
            )
            .await;
        assert_eq!(response.location.as_deref(), Some("/"));
        let user = signed_in_as(&app, &response.cookie.unwrap())
            .await
            .expect("signed in");
        assert_eq!(user.cid, 9990004);
        assert!(!user.is_home);
        assert!(!user.is_some_staff);
        let row: Controller = sqlx::query_as(sql::GET_CONTROLLER_BY_CID)
            .bind(9990004)
            .fetch_one(&app.state.db)
            .await
            .unwrap();
        assert_eq!(row.home_facility, "ZLC");
        assert!(!row.is_on_roster);
        assert_eq!(row.roles, "");
        assert_eq!(row.operating_initials, None);
        assert_eq!(row.join_date, None);
        assert_eq!(count(&app, "controller").await, 2);
    }

    /// AC5: a CID that's already in the DB is refused, and its row isn't changed.
    #[tokio::test]
    async fn test_create_refuses_existing_cid() {
        let app = TestApp::new(true).await;
        seed(&app, 9990001, "Alex", "Atm", "ATM").await;
        let before = controller_row(&app, 9990001).await;
        assert!(before.is_some());
        let response = app
            .post(
                "/auth/dev/create",
                None,
                "cid=9990001&first_name=Someone&last_name=Else&rating=1&home_facility=ZLC&role_WM=on",
            )
            .await;
        assert_eq!(response.status, StatusCode::SEE_OTHER);
        assert_eq!(response.location.as_deref(), Some("/auth/dev"));
        let cookie = response.cookie.expect("a session for the message");
        assert!(signed_in_as(&app, &cookie).await.is_none());
        assert_eq!(controller_row(&app, 9990001).await, before);
        assert_eq!(count(&app, "controller").await, 1);
        let page = app.get("/auth/dev", Some(&cookie)).await;
        assert!(page.body.contains("CID 9990001 is already in the database"));

        // a form that isn't filled in creates nothing either
        let response = app
            .post(
                "/auth/dev/create",
                None,
                "cid=9990005&first_name=&last_name=&rating=2&home_facility=ZDV",
            )
            .await;
        assert_eq!(response.location.as_deref(), Some("/auth/dev#create"));
        assert_eq!(count(&app, "controller").await, 1);
    }
}
