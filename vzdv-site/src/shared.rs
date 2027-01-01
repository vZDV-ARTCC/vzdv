//! Structs and data to be shared across multiple parts of the site.

use crate::vatusa;
use anyhow::{Result, bail};
use axum::extract::rejection::FormRejection;
use axum::{
    http::StatusCode,
    response::{Html, IntoResponse, Redirect, Response},
};
use chrono::{DateTime, NaiveDateTime, TimeZone, Utc};
use itertools::Itertools;
use log::{error, info, warn};
use mini_moka::sync::Cache;
use minijinja::{AutoEscape, Environment, Value, context};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{Pool, Sqlite};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Arc,
    sync::OnceLock,
    time::Instant,
};
use tower_sessions_sqlx_store::sqlx::SqlitePool;
use vzdv::aviation::{AirportWeather, parse_metar};
use vzdv::config::ConfigIDS;
use vzdv::runways::AirportRunways;
use vzdv::{
    GENERAL_HTTP_CLIENT, PermissionsGroup,
    config::Config,
    controller_can_see,
    email::{self, send_mail},
    roster_log::{self, RosterWatch},
    sql::{self, Controller, SopInitial},
    vatusa::VatusaError,
};

/// Where a roster controller stands on reading and initialing one resource.
///
/// A resource's `updated` date is when its current version was posted, so an
/// initial only covers that version if it was made at or after that date.
/// Earlier initials stay in the DB as history.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "state", content = "date", rename_all = "lowercase")]
pub enum InitialStatus {
    /// Initialed the current version, on this date.
    Current(DateTime<Utc>),
    /// Last initialed an earlier version, on this date.
    Outdated(DateTime<Utc>),
    /// Has never initialed this document.
    Missing,
}

impl InitialStatus {
    pub fn new(latest_initial: Option<DateTime<Utc>>, version_posted: DateTime<Utc>) -> Self {
        match latest_initial {
            Some(date) if date >= version_posted => Self::Current(date),
            Some(date) => Self::Outdated(date),
            None => Self::Missing,
        }
    }

    pub fn is_current(&self) -> bool {
        matches!(self, Self::Current(_))
    }
}

/// Most recent initial date for each `(cid, resource_id)` pair.
pub fn latest_initials(initials: &[SopInitial]) -> HashMap<(u32, u32), DateTime<Utc>> {
    let mut latest: HashMap<(u32, u32), DateTime<Utc>> = HashMap::new();
    for initial in initials {
        latest
            .entry((initial.cid, initial.resource_id))
            .and_modify(|date| *date = (*date).max(initial.created_date))
            .or_insert(initial.created_date);
    }
    latest
}

/// Discord webhook for reporting errors.
///
/// Here as a global since the error handling functions don't
/// otherwise have access to the loaded config struct.
pub static ERROR_WEBHOOK: OnceLock<String> = OnceLock::new();

/// Error handling for all possible issues.
#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error(transparent)]
    Session(#[from] tower_sessions::session::Error),
    #[error(transparent)]
    Templates(#[from] minijinja::Error),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
    #[error(transparent)]
    HttpCall(#[from] reqwest::Error),
    #[error("remote site query of {0} returned status {1}")]
    HttpResponse(&'static str, u16),
    #[error(transparent)]
    VatsimApi(#[from] vatsim_utils::errors::VatsimUtilError),
    #[error("error reading the VATSIM feed: {0}")]
    VatsimFeed(anyhow::Error),
    #[error("error accessing VATUSA API: {0}")]
    VatusaApi(VatusaError),
    #[error(transparent)]
    ChronoParse(#[from] chrono::ParseError),
    #[error(transparent)]
    ChronoTimezone(#[from] chrono_tz::ParseError),
    #[error("other chrono error")]
    ChronoOther(&'static str),
    #[error(transparent)]
    NumberParsing(#[from] std::num::ParseIntError),
    #[error(transparent)]
    FormExtractionRejection(#[from] FormRejection),
    #[error("could not get value of form key")]
    MultipartFormGet,
    #[error(transparent)]
    MultipartFormParsing(#[from] axum::extract::multipart::MultipartError),
    #[error("error sending an email: {0}")]
    EmailError(anyhow::Error),
    #[error(transparent)]
    FileWriteError(#[from] std::io::Error),
    #[error(transparent)]
    JsonProcessingError(#[from] serde_json::Error),
    #[error("error removing controller from roster: {0}")]
    RosterRemovalError(&'static str),
    #[error("generic error {0}: {1}")]
    GenericFallback(&'static str, anyhow::Error),
}

impl AppError {
    fn friendly_message(&self) -> &'static str {
        match self {
            Self::Session(_) => "Issue accessing session data",
            Self::Templates(_) => "Issue generating page",
            Self::Database(_) => "Issue accessing database",
            Self::HttpCall(_) => "Issue sending HTTP call",
            Self::HttpResponse(_, _) => "Issue processing HTTP response",
            Self::VatsimApi(_) | Self::VatsimFeed(_) => "Issue accessing VATSIM API",
            Self::VatusaApi(_) => "Issue accessing VATUSA API",
            Self::ChronoParse(_) => "Issue processing time data",
            Self::ChronoTimezone(_) => "Issue processing timezone data",
            Self::ChronoOther(_) => "Issue processing time",
            Self::NumberParsing(_) => "Issue parsing numbers",
            Self::FormExtractionRejection(_) => "Issue getting info from you",
            Self::MultipartFormGet => "Issue parsing form key",
            Self::MultipartFormParsing(_) => "Issue parsing form submission",
            Self::EmailError(_) => "Issue sending an email",
            Self::FileWriteError(_) => "Writing to a file",
            Self::JsonProcessingError(_) => "error processing JSON",
            Self::RosterRemovalError(_) => "error removing controller from roster",
            Self::GenericFallback(_, _) => "Unknown error",
        }
    }
}

/// Try to construct the error page.
fn try_build_error_page(error: AppError) -> Result<String, AppError> {
    let mut env = Environment::new();
    env.set_auto_escape_callback(html_auto_escape);
    env.add_function("static_url", crate::static_files::static_url_function);
    env.add_template("_layout.jinja", include_str!("../templates/_layout.jinja"))?;
    env.add_template("_error.jinja", include_str!("../templates/_error.jinja"))?;
    let template = env.get_template("_error.jinja")?;
    let rendered = template.render(context! {
        error => error.friendly_message(),
        no_links => true,
    })?;
    Ok(rendered)
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let error_msg = format!("{self}");
        error!("Unhandled error: {error_msg}");
        let status = match &self {
            Self::FormExtractionRejection(e) => match e {
                FormRejection::FailedToDeserializeForm(_)
                | FormRejection::FailedToDeserializeFormBody(_) => StatusCode::BAD_REQUEST,
                FormRejection::InvalidFormContentType(_) => StatusCode::UNSUPPORTED_MEDIA_TYPE,
                _ => StatusCode::INTERNAL_SERVER_ERROR,
            },
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };

        // report errors to Discord webhook
        tokio::spawn(async move {
            if let Some(url) = ERROR_WEBHOOK.get() {
                let res = GENERAL_HTTP_CLIENT
                    .post(url)
                    .json(&json!({
                        "content": format!("Error occurred, returning status {status}: {error_msg}")
                    }))
                    .send()
                    .await;
                if let Err(e) = res {
                    error!("Could not send error to Discord webhook: {e}");
                }
            }
        });

        // attempt to construct the error page, falling back to simple plain text if anything failed
        match try_build_error_page(self) {
            Ok(body) => (status, Html(body)).into_response(),
            Err(e) => {
                error!("Error building error page: {e}");
                (status, "Something went very wrong").into_response()
            }
        }
    }
}

/// Data wrapper for items in the server-side cache.
#[derive(Clone)]
pub struct CacheEntry {
    pub inserted: Instant,
    pub data: String,
}

impl CacheEntry {
    /// Wrap the data with a timestamp.
    pub fn new(data: String) -> Self {
        Self {
            inserted: Instant::now(),
            data,
        }
    }
}

/// App's state, available in all handlers via an extractor.
pub struct AppState {
    /// App config
    pub config: Config,
    /// Base sector configuration (frequencies and areas only; splits live in the DB).
    pub sectors_config: vzdv::splits::SectorsConfig,
    /// IDS config
    pub ids_config: ConfigIDS,
    /// The SOPs and LOAs of each IDS airport, by title; see `vzdv::ids_documents`.
    pub ids_documents: vzdv::ids_documents::IdsDocuments,
    /// Runways of the config's airports, by config code; see `vzdv::runways`.
    pub runways: BTreeMap<String, AirportRunways>,
    pub ids_cache: crate::endpoints::ids::IdsCache,
    /// Recent IDS weather and chart lookups
    pub ids_lookups: crate::endpoints::ids_lookup::LookupCache,
    /// Keys for checking vATIS IDS update tokens
    pub vatis_keys: crate::vatis_jwt::VatisKeys,
    /// The SIGMETs, convective SIGMETs and CWAs near ZDV, read in the background
    pub weather_warnings: crate::endpoints::ids_warnings::WeatherWarnings,
    /// The rules filed routes are checked against, and the last verdicts
    pub route_checker: vzdv::routes::check::Checker,
    /// Where the points of a route are, if the file could be read
    #[expect(dead_code, reason = "for the map of a route, vzdv-work#99")]
    pub navdata: Option<Arc<vzdv::routes::navdata::NavData>>,
    /// Access to the DB
    pub db: SqlitePool,
    /// Loaded templates
    pub templates: Environment<'static>,
    /// Server-side cache for heavier-compute rendered templates
    pub cache: Cache<String, CacheEntry>,
}

/// Key for user info CRUD in session.
pub const SESSION_USER_INFO_KEY: &str = "USER_INFO";
/// Key for flashed messages CRUD in session.
pub const SESSION_FLASHED_MESSAGES_KEY: &str = "FLASHED_MESSAGES";

/// Data stored in the user's session.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct UserInfo {
    pub cid: u32,
    pub first_name: String,
    pub last_name: String,

    pub is_home: bool,
    /// Sessions from before this field existed won't have it.
    #[serde(default)]
    pub on_roster: bool,

    pub is_some_staff: bool,
    pub is_named_staff: bool,
    pub is_training_staff: bool,
    pub is_event_staff: bool,
    pub is_admin: bool,
}

pub async fn refresh_roster_status(
    db: &SqlitePool,
    session: &tower_sessions::Session,
) -> Result<(), AppError> {
    if let Some(mut user) = session.get::<UserInfo>(SESSION_USER_INFO_KEY).await? {
        let on_roster = sqlx::query_scalar::<_, bool>(sql::GET_CONTROLLER_ROSTER_STATUS)
            .bind(user.cid)
            .fetch_optional(db)
            .await?
            .unwrap_or(false);
        if user.on_roster != on_roster {
            user.on_roster = on_roster;
            session.insert(SESSION_USER_INFO_KEY, user).await?;
        }
    }
    Ok(())
}

impl UserInfo {
    /// Session data for a user signing in, with their access from their DB row
    /// if they have one.
    pub fn new(
        cid: u32,
        first_name: String,
        last_name: String,
        controller: &Option<Controller>,
    ) -> Self {
        // staff roles count only while on the roster, as in `controller_can_see`
        let roles: Vec<_> = match controller {
            Some(controller) if controller.is_on_roster => {
                controller.roles.split_terminator(',').collect::<Vec<_>>()
            }
            _ => Vec::new(),
        };
        Self {
            cid,
            first_name,
            last_name,

            is_home: controller
                .as_ref()
                .map(|c| c.home_facility == "ZDV")
                .unwrap_or_default(),

            on_roster: controller.as_ref().is_some_and(|c| c.is_on_roster),
            is_some_staff: !roles.is_empty(),
            is_named_staff: controller_can_see(controller, PermissionsGroup::NamedPosition),
            is_training_staff: controller_can_see(controller, PermissionsGroup::TrainingTeam),
            is_event_staff: controller_can_see(controller, PermissionsGroup::EventsTeam),
            is_admin: controller_can_see(controller, PermissionsGroup::Admin),
        }
    }
}

/// Returns a response to redirect to the homepage for non-staff users.
///
/// This function checks the database to ensure that the staff member is
/// still actually a staff member at the time of making the request.
///
/// So long as the permissions being checked against aren't `PermissionsGroup::Anon`,
/// it's safe to assume that `user_info` is `Some<UserInfo>`.
pub async fn reject_if_not_in(
    state: &Arc<AppState>,
    user_info: &Option<UserInfo>,
    permissions: PermissionsGroup,
) -> Option<Redirect> {
    if is_user_member_of(state, user_info, permissions).await {
        None
    } else {
        info!(
            "Rejected access for {} to a resource",
            user_info.as_ref().map(|ui| ui.cid).unwrap_or_default()
        );
        Some(Redirect::to("/"))
    }
}

/// Return whether the user is a member of the corresponding staff group.
///
/// This function checks the database to ensure that the staff member is
/// still actually a staff member at the time of making the request.
///
/// So long as the permissions being checked against aren't `PermissionsGroup::Anon`,
/// it's safe to assume that `user_info` is `Some<UserInfo>`.
pub async fn is_user_member_of(
    state: &Arc<AppState>,
    user_info: &Option<UserInfo>,
    permissions: PermissionsGroup,
) -> bool {
    if user_info.is_none() {
        return false;
    }
    let user_info = user_info.as_ref().unwrap();
    let controller: Option<Controller> = match sqlx::query_as(sql::GET_CONTROLLER_BY_CID)
        .bind(user_info.cid)
        .fetch_optional(&state.db)
        .await
    {
        Ok(c) => c,
        Err(e) => {
            error!("Unknown controller with CID {}: {e}", user_info.cid);
            return false;
        }
    };
    controller_can_see(&controller, permissions)
}

/// Convert an HTML `datetime-local` input and JS timezone name to a UTC timestamp.
///
/// Kind of annoying.
pub fn js_timestamp_to_utc(timestamp: &str, timezone: &str) -> Result<NaiveDateTime, AppError> {
    let tz: chrono_tz::Tz = timezone.parse()?;
    let original = NaiveDateTime::parse_from_str(timestamp, "%Y-%m-%dT%H:%M")?;
    let converted = tz
        .from_local_datetime(&original)
        .single()
        .ok_or_else(|| AppError::ChronoOther("Error parsing HTML datetime"))?
        .naive_utc();
    Ok(converted)
}

/// Send message to the audit webhook.
pub fn post_audit(config: &Config, message: String) {
    let audit_webhook = config.discord.webhooks.audit.clone();
    tokio::spawn(async move {
        let res = GENERAL_HTTP_CLIENT
            .post(&audit_webhook)
            .json(&json!({ "content": message }))
            .send()
            .await;
        if let Err(e) = res {
            error!("Could not send info to audit webhook: {e}");
        }
    });
}

/// The site's templates are all HTML: escape every value they print.
pub fn html_auto_escape(_template_name: &str) -> AutoEscape {
    AutoEscape::Html
}

/// Clean HTML that comes from outside the site's own templates (VATUSA training notes,
/// event descriptions, the KDEN runway table) for direct rendering in the page.
///
/// `ammonia` keeps formatting tags and drops everything that can run script: `<script>`,
/// event handler attributes, `javascript:` links, forms and the like. The result is marked
/// safe, so a template prints it as HTML instead of escaping it.
pub fn sanitize_html(s: &str) -> Value {
    Value::from_safe_string(ammonia::clean(s))
}

/// Add an audit log message to the DB.
///
/// If `log` is true, then the message is also logged via `log::info!`.
pub async fn record_log(message: String, db: &Pool<Sqlite>, log: bool) -> Result<(), AppError> {
    sqlx::query(sql::CREATE_LOG)
        .bind(&message)
        .bind(Utc::now())
        .execute(db)
        .await?;
    if log {
        info!("{message}");
    }
    Ok(())
}

/// Logs what a staff member's request changes in a controller's record.
///
/// Start it before the change, and log right after each write to the DB, before anything
/// else that can end the request with an error.
pub struct StaffChange<'a> {
    db: &'a Pool<Sqlite>,
    cid: u32,
    cause: String,
    watch: RosterWatch,
}

impl<'a> StaffChange<'a> {
    /// `by` is the staff member, `cid` the controller and `route` what was requested.
    pub async fn start(db: &'a Pool<Sqlite>, by: u32, cid: u32, route: &str) -> Self {
        Self {
            db,
            cid,
            cause: format!("staff {by} with {route}"),
            watch: RosterWatch::start(db, cid).await,
        }
    }

    /// Log what is different in the DB since the start, or since the last call.
    pub async fn log(&mut self) {
        self.watch.log(self.db, &self.cause).await;
    }

    /// Log that VATUSA took the change, which the DB only gets if nothing fails after it.
    pub fn log_vatusa_accepted(&self, what: &str) {
        info!(
            "{} {} {what} at VATUSA by {}.",
            roster_log::PREFIX,
            self.cid,
            self.cause
        );
    }
}

/// Remove a controller from the facility roster, either home or visiting.
///
/// This method updates VATUSA and the DB (the controller is taken off the roster
/// and their certifications are deleted), but communicating success/failure
/// to the user initiating this action is the calling code's responsibility.
/// `route` is the request that asked for it, for the log.
pub async fn remove_controller_from_roster(
    cid: u32,
    remover: u32,
    route: &str,
    reason: &str,
    db: &Pool<Sqlite>,
    config: &Config,
) -> Result<(), AppError> {
    let controller: Option<Controller> = sqlx::query_as(sql::GET_CONTROLLER_BY_CID)
        .bind(cid)
        .fetch_optional(db)
        .await?;
    let controller = match controller {
        Some(c) => c,
        None => {
            warn!("{remover} tried to remove unknown controller {cid} from roster");
            return Err(AppError::RosterRemovalError("unknown controller"));
        }
    };
    if !controller.is_on_roster {
        warn!("{remover} tried to remove off-roster controller {cid}");
        return Err(AppError::RosterRemovalError("off-roster controller"));
    }
    let home_controller = controller.home_facility == "ZDV";
    let mut change = StaffChange::start(db, remover, cid, route).await;
    // update VATUSA
    if home_controller {
        vatusa::remove_home_controller(
            cid,
            &remover.to_string(),
            reason,
            &config.vatsim.vatusa_api_key,
        )
        .await?;
        change.log_vatusa_accepted("removed from the home roster");
    } else {
        vatusa::remove_visiting_controller(cid, reason, &config.vatsim.vatusa_api_key)
            .await
            .map_err(|_| AppError::RosterRemovalError("error with VATUSA"))?;
        change.log_vatusa_accepted("removed from the visiting roster");
        // emails must be sent for removing visiting controllers, as VATUSA does not notify
        let controller_info =
            vatusa::get_controller_info(cid, Some(&config.vatsim.vatusa_api_key)).await?;
        if let Some(ref email) = controller_info.email {
            send_mail(
                config,
                db,
                &format!(
                    "{} {}",
                    controller_info.first_name, controller_info.last_name
                ),
                email,
                email::templates::VISITOR_REMOVED,
                None,
            )
            .await
            .map_err(AppError::EmailError)?;
        } else {
            warn!("Could not send visitor removal email for {cid} due to lack of email address");
        }
    }

    // update DB
    sqlx::query(sql::UPDATE_REMOVED_FROM_ROSTER)
        .bind(cid)
        .execute(db)
        .await?;
    let certs_deleted = sqlx::query(sql::DELETE_CERTIFICATIONS_FOR)
        .bind(cid)
        .execute(db)
        .await;
    change.log().await;
    certs_deleted?;
    record_log(
        format!(
            "{remover} removed {cid} from {} roster: {reason}",
            if home_controller { "home" } else { "visiting " }
        ),
        db,
        true,
    )
    .await?;
    Ok(())
}

/// The airports on the weather page: `[weather] all` and the airports with an
/// IDS procedure, by FAA identifier.
pub fn weather_page_airports(state: &AppState) -> HashSet<String> {
    state
        .config
        .weather
        .all
        .iter()
        .cloned()
        .chain(
            state
                .ids_config
                .0
                .keys()
                .map(|icao| icao.strip_prefix('K').unwrap_or(icao).to_string()),
        )
        .collect()
}

/// The one request for [`get_all_weather`]'s METARs.
pub(crate) fn all_weather_url(state: &AppState) -> String {
    let config_airports = state.config.airports.all.iter().map(|a| a.code.clone());
    format!(
        "https://metar.vatsim.net/{}",
        weather_page_airports(state)
            .into_iter()
            .chain(config_airports)
            .unique()
            .map(|s| format!("K{s}"))
            .sorted()
            .join(",")
    )
}

/// METARs for the weather page and every config airport, which the IDS
/// shows, in one request cached for 5 minutes.
pub async fn get_all_weather(state: &AppState) -> Result<Vec<AirportWeather>> {
    let cache_key = "METAR_FULL".to_string();

    if let Some(cached) = state.cache.get(&cache_key) {
        let elapsed = Instant::now() - cached.inserted;
        if elapsed.as_secs() < 300 {
            return Ok(serde_json::from_str(&cached.data)?);
        }
        state.cache.invalidate(&cache_key);
    }

    let resp = GENERAL_HTTP_CLIENT
        .get(all_weather_url(state))
        .send()
        .await?;
    if !resp.status().is_success() {
        error!("METAR API returned status {}", resp.status());
        bail!("METAR API returned status {}", resp.status());
    }
    let text = resp.text().await?;
    let metar_list: Vec<_> = text
        .split_terminator('\n')
        .flat_map(|line| {
            parse_metar(line).map_err(|e| {
                let airport = line.split(' ').next().unwrap_or("Unknown");
                warn!("Metar parsing failure for {airport}: {e}");
                anyhow::anyhow!(e)
            })
        })
        .collect();

    let metar_list_json = serde_json::to_string(&metar_list)?;
    state
        .cache
        .insert(cache_key, CacheEntry::new(metar_list_json));

    Ok(metar_list)
}

#[cfg(test)]
mod tests {
    use super::{InitialStatus, UserInfo, latest_initials, sanitize_html};
    use chrono::{DateTime, TimeZone, Utc};
    use sqlx::{Executor, sqlite::SqlitePoolOptions};
    use vzdv::sql::{self, Resource, SopInitial};

    fn day(d: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, d, 12, 0, 0).unwrap()
    }

    fn initial(cid: u32, resource_id: u32, created_date: DateTime<Utc>) -> SopInitial {
        SopInitial {
            id: 0,
            cid,
            resource_id,
            created_date,
        }
    }

    #[test]
    fn test_initial_status() {
        let posted = day(10);
        assert_eq!(
            InitialStatus::new(Some(day(12)), posted),
            InitialStatus::Current(day(12))
        );
        assert_eq!(
            InitialStatus::new(Some(posted), posted),
            InitialStatus::Current(posted)
        );
        assert_eq!(
            InitialStatus::new(Some(day(3)), posted),
            InitialStatus::Outdated(day(3))
        );
        assert_eq!(InitialStatus::new(None, posted), InitialStatus::Missing);
    }

    #[test]
    fn test_initial_status_after_new_version_without_initials() {
        // the version posted on the 10th needed initials; the one on the 20th didn't
        let resource = Resource {
            updated: day(20),
            initials_since: Some(day(10)),
            ..Default::default()
        };
        let since = resource.initials_required_since();
        assert_eq!(
            InitialStatus::new(Some(day(12)), since),
            InitialStatus::Current(day(12))
        );
        assert_eq!(
            InitialStatus::new(Some(day(3)), since),
            InitialStatus::Outdated(day(3))
        );
        // controllers who never initialed it still need to
        assert_eq!(InitialStatus::new(None, since), InitialStatus::Missing);

        // a new version that needs initials doesn't keep earlier ones
        let resource = Resource {
            updated: day(20),
            initials_since: None,
            ..Default::default()
        };
        assert_eq!(
            InitialStatus::new(Some(day(12)), resource.initials_required_since()),
            InitialStatus::Outdated(day(12))
        );
    }

    #[test]
    fn test_latest_initials() {
        let latest = latest_initials(&[
            initial(1, 5, day(12)),
            initial(1, 5, day(2)),
            initial(1, 6, day(4)),
            initial(2, 5, day(7)),
        ]);
        assert_eq!(latest.len(), 3);
        assert_eq!(latest[&(1, 5)], day(12));
        assert_eq!(latest[&(1, 6)], day(4));
        assert_eq!(latest[&(2, 5)], day(7));
    }

    /// vzdv-work#64 AC1: the statement `remove_controller_from_roster` runs on the DB
    /// clears the removed controller's roles. (The VATUSA call it makes first can't run in
    /// a test, so the statement is run on its own.)
    #[tokio::test]
    async fn roster_removal_clears_roles() {
        let db = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        db.execute(sql::CREATE_TABLES).await.unwrap();
        sqlx::query(
            "INSERT INTO controller (cid, first_name, last_name, email, operating_initials, \
             rating, status, home_facility, is_on_roster, roles, join_date) \
             VALUES (1, 'Test', 'User', '', 'TU', 5, 'active', 'ZDV', TRUE, 'ATM', \
             '2024-01-01T00:00:00Z')",
        )
        .execute(&db)
        .await
        .unwrap();

        sqlx::query(sql::UPDATE_REMOVED_FROM_ROSTER)
            .bind(1)
            .execute(&db)
            .await
            .unwrap();

        let removed: (bool, String, String, Option<String>) = sqlx::query_as(
            "SELECT is_on_roster, roles, home_facility, operating_initials \
             FROM controller WHERE cid=1",
        )
        .fetch_one(&db)
        .await
        .unwrap();
        assert_eq!(removed, (false, String::new(), String::new(), None));
    }

    /// vzdv-work#64: signing in off the roster with roles left in the row gives no staff
    /// flag (the Admin menu, Discord IDs); on the roster the same row gives them all.
    #[test]
    fn user_info_staff_flags_need_the_roster() {
        let mut controller = vzdv::sql::Controller {
            cid: 123,
            home_facility: "ZDV".to_owned(),
            roles: "ATM".to_owned(),
            is_on_roster: false,
            ..Default::default()
        };
        let flags = |controller: &vzdv::sql::Controller| {
            let user = UserInfo::new(
                123,
                "Test".to_owned(),
                "User".to_owned(),
                &Some(controller.clone()),
            );
            [
                user.is_some_staff,
                user.is_named_staff,
                user.is_training_staff,
                user.is_event_staff,
                user.is_admin,
            ]
        };
        assert_eq!(flags(&controller), [false; 5]);

        controller.is_on_roster = true;
        assert_eq!(flags(&controller), [true; 5]);
    }

    #[test]
    fn legacy_user_info_defaults_off_roster() {
        let value = serde_json::json!({
            "cid": 123, "first_name": "Test", "last_name": "User",
            "is_home": true, "is_some_staff": false, "is_named_staff": false,
            "is_training_staff": false, "is_event_staff": false, "is_admin": false
        });
        let user: UserInfo = serde_json::from_value(value).unwrap();
        assert!(!user.on_roster);
    }

    #[test]
    fn test_sanitize_html() {
        let clean = |s: &str| sanitize_html(s).to_string();

        // formatting and line breaks stay
        assert_eq!(
            clean("<b>Good</b> session<br>next <i>time</i>"),
            "<b>Good</b> session<br>next <i>time</i>"
        );
        // plain text stays as it is
        assert_eq!(clean("Worked DEN_APP, 2 hours"), "Worked DEN_APP, 2 hours");

        // what can run script is gone
        for dirty in [
            r#"foo <script src="https://example.com">run()</script> bar"#,
            r#"foo <SCRIPT>run()</SCRIPT> bar"#,
            r#"<img src="x" onerror="run()">"#,
            r#"<a href="javascript:run()">here</a>"#,
            r#"<svg><script>run()</script></svg>"#,
            r#"<iframe src="https://example.com"></iframe>"#,
        ] {
            let html = clean(dirty).to_lowercase();
            for bad in [
                "<script",
                "run()",
                "onerror",
                "javascript:",
                "<iframe",
                "<svg",
            ] {
                assert!(!html.contains(bad), "{dirty:?} gave {html:?}");
            }
        }

        // forms and buttons are dropped, their text stays
        let form = clean(
            r#"<form method="POST" action="https://example.com"><button type="submit">Go</button></form>"#,
        );
        assert!(
            !form.contains("<form") && !form.contains("<button"),
            "{form}"
        );
        assert!(form.contains("Go"), "{form}");

        // the result is marked safe, so templates print it as HTML
        assert!(sanitize_html("<b>x</b>").is_safe());
    }
}
