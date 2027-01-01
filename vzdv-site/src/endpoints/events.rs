//! Endpoints for viewing and registering for events.
//!
//! The CRUD of events themselves is under /admin routes.

use crate::{
    flashed_messages::{self, MessageLevel, push_flashed_message},
    shared::{
        AppError, AppState, SESSION_USER_INFO_KEY, UserInfo, is_user_member_of,
        js_timestamp_to_utc, record_log, reject_if_not_in,
    },
    vatusa::get_controller_info,
};
use axum::{
    Form, Router,
    extract::{DefaultBodyLimit, Multipart, Path, State},
    http::{StatusCode, header},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
};
use chrono::{DateTime, Utc};
use itertools::Itertools;
use log::debug;
use minijinja::context;
use serde::{Deserialize, Serialize};
use sqlx::{Pool, Sqlite};
use std::collections::HashMap;
use std::fmt;
use std::path::Path as FilePath;
use std::sync::Arc;
use tower_sessions::Session;
use uuid::Uuid;
use vzdv::{
    ControllerRating, PermissionsGroup,
    db::begin_write,
    sql::{
        self, Certification, Controller, Event, EventCicPosition, EventPosition, EventRegistration,
    },
};

/// Longest allowed name for a CIC position's category.
const CIC_CATEGORY_MAX_LENGTH: usize = 32;

/// Categories that event positions are grouped into.
const POSITION_CATEGORIES: [&str; 3] = ["Enroute", "TRACON", "Local"];

/// One of a controller's ranked choices when registering for an event.
#[derive(Debug, PartialEq)]
enum RegistrationChoice {
    Empty,
    /// A specific position, by ID
    Position(u32),
    /// Any position in the category
    Any(&'static str),
}

impl RegistrationChoice {
    /// Parse a value from the register form's dropdown.
    ///
    /// Positions that aren't part of the event and unknown categories are
    /// treated as empty, as can happen if staff delete a position while
    /// someone has the form open.
    fn parse(value: &str, positions: &[EventPosition]) -> Self {
        if let Some(category) = value.strip_prefix("any:") {
            return match POSITION_CATEGORIES.iter().find(|&&c| c == category) {
                Some(category) => Self::Any(category),
                None => Self::Empty,
            };
        }
        match value.parse() {
            Ok(id) if positions.iter().any(|position| position.id == id) => Self::Position(id),
            _ => Self::Empty,
        }
    }

    fn position(&self) -> Option<u32> {
        match self {
            Self::Position(id) => Some(*id),
            _ => None,
        }
    }

    fn any_category(&self) -> Option<&'static str> {
        match self {
            Self::Any(category) => Some(category),
            _ => None,
        }
    }
}

impl fmt::Display for RegistrationChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(f, "0"),
            Self::Position(id) => write!(f, "{id}"),
            Self::Any(category) => write!(f, "any:{category}"),
        }
    }
}

/// Format a controller's name for display on the event page
fn format_controller_name(controller: &Controller) -> String {
    format!(
        "{} {} ({})",
        controller.first_name,
        controller.last_name,
        match controller.operating_initials.as_deref() {
            Some(oi) if !oi.is_empty() => oi,
            _ => "??",
        }
    )
}

/// A controller's best certification in one position group, like "GC T1".
#[derive(Debug, Clone, Serialize)]
struct CertSummary {
    /// Position group and tier, like "GC T1".
    label: String,
    /// Held as a solo cert rather than fully certified.
    solo: bool,
}

impl std::fmt::Display for CertSummary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.solo {
            write!(f, "{} solo", self.label)
        } else {
            write!(f, "{}", self.label)
        }
    }
}

/// Certification summaries by controller CID. Controllers who hold
/// nothing that counts have no entry.
type ControllerCerts = HashMap<u32, Vec<CertSummary>>;

/// Split a configured certification name like "APP T2 GJT" into its
/// position group ("APP") and tier number (2).
///
/// The group is the first word and the tier is the first later word of
/// the form "T<number>". Names without both aren't tiered.
fn parse_cert_tier(name: &str) -> Option<(&str, u8)> {
    let mut words = name.split_whitespace();
    let group = words.next()?;
    let tier = words.find_map(|word| {
        let number = word.strip_prefix(['T', 't'])?;
        if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        number.parse().ok()
    })?;
    Some((group, tier))
}

/// Summarize a controller's certifications as the highest tier they hold
/// in each position group, like "GC T1" or "LC T2".
///
/// Groups and tiers come from the configured certification names (see
/// [`parse_cert_tier`]); a lower tier number outranks a higher one. Groups
/// are in the order they first appear in the config, and groups where
/// the controller holds nothing are left out.
///
/// `held` is the controller's certifications as (name, value) pairs.
/// "certified" and "solo" count, and a certified tier beats a solo one
/// at the same tier; "training" and "none" don't. Held certifications
/// that aren't in the config, or whose name has no tier, are ignored.
fn summarize_certs<'a>(
    configured: &[String],
    held: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Vec<CertSummary> {
    // each group's best (tier, solo); lower sorts better
    let mut best: Vec<(&str, Option<(u8, bool)>)> = Vec::new();
    for (group, _) in configured.iter().filter_map(|name| parse_cert_tier(name)) {
        if !best.iter().any(|(g, _)| *g == group) {
            best.push((group, None));
        }
    }
    for (name, value) in held {
        let solo = match value {
            "certified" => false,
            "solo" => true,
            _ => continue,
        };
        let Some((group, tier)) = configured
            .iter()
            .find(|c| c.as_str() == name)
            .and_then(|c| parse_cert_tier(c))
        else {
            continue;
        };
        if let Some((_, current)) = best.iter_mut().find(|(g, _)| *g == group)
            && current.is_none_or(|current| (tier, solo) < current)
        {
            *current = Some((tier, solo));
        }
    }
    best.into_iter()
        .filter_map(|(group, top)| {
            top.map(|(tier, solo)| CertSummary {
                label: format!("{group} T{tier}"),
                solo,
            })
        })
        .collect()
}

/// Load and summarize every controller's certifications in one query.
async fn load_controller_certs(
    db: &Pool<Sqlite>,
    configured: &[String],
) -> Result<ControllerCerts, AppError> {
    let certifications: Vec<Certification> = sqlx::query_as(sql::GET_ALL_CERTIFICATIONS)
        .fetch_all(db)
        .await?;
    Ok(certifications
        .iter()
        .into_group_map_by(|cert| cert.cid)
        .into_iter()
        .map(|(cid, held)| {
            let summary = summarize_certs(
                configured,
                held.iter().map(|c| (c.name.as_str(), c.value.as_str())),
            );
            (cid, summary)
        })
        .filter(|(_, summary)| !summary.is_empty())
        .collect())
}

/// Whether the controller is visiting: on the roster with another home facility.
fn is_visitor(controller: &Controller) -> bool {
    controller.is_on_roster && controller.home_facility != "ZDV"
}

/// Format a controller for the staff assignment dropdowns with their
/// rating, visitor status, and certs, like
/// "Will Mullaney (WM) - C1 (V) [GC T1, LC T1]".
fn format_controller_option(controller: &Controller, certs: &ControllerCerts) -> String {
    let mut option = format_controller_name(controller);
    if let Ok(rating) = ControllerRating::try_from(controller.rating) {
        option.push_str(" - ");
        option.push_str(rating.as_str());
    }
    if is_visitor(controller) {
        option.push_str(" (V)");
    }
    if let Some(certs) = certs.get(&controller.cid) {
        option.push_str(&format!(" [{}]", certs.iter().join(", ")));
    }
    option
}

/// Options for the staff "Sign-ups" dropdown: controllers with an active
/// sign-up, labelled the same as in the on-roster dropdown. Someone no
/// longer on the roster falls back to their name and rating.
fn signup_options(
    registrations: &[EventRegistrationDisplay],
    on_roster: &[(u32, String)],
) -> Vec<(u32, String)> {
    registrations
        .iter()
        .filter(|registration| registration.withdrawn_at.is_none() && registration.cid != 0)
        .map(|registration| {
            let label = on_roster
                .iter()
                .find(|(cid, _)| *cid == registration.cid)
                .map(|(_, label)| label.clone())
                .unwrap_or_else(|| registration.controller.clone());
            (registration.cid, label)
        })
        .sorted_by(|a, b| a.1.cmp(&b.1))
        .collect()
}

/// Get a list of upcoming events optionally with unpublished events.
pub async fn query_for_events(db: &Pool<Sqlite>, show_all: bool) -> sqlx::Result<Vec<Event>> {
    let now = Utc::now();
    let events: Vec<Event> = if show_all {
        sqlx::query_as(sql::GET_ALL_EVENTS).fetch_all(db).await?
    } else {
        sqlx::query_as(sql::GET_PUBLISHED_EVENTS)
            .fetch_all(db)
            .await?
    };
    let events = events
        .iter()
        .filter(|event| event.end >= now)
        .cloned()
        .collect();
    Ok(events)
}

/// Render a snippet that lists published upcoming events.
///
/// No controls are rendered; instead each event links to the full
/// page for that single event.
async fn snippet_get_upcoming_events(
    State(state): State<Arc<AppState>>,
    session: Session,
) -> Result<Html<String>, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    let show_all = is_user_member_of(&state, &user_info, PermissionsGroup::EventsTeam).await;
    let events = query_for_events(&state.db, show_all).await?;
    let template = state
        .templates
        .get_template("events/upcoming_events_snippet.jinja")?;
    let rendered = template.render(context! { user_info, events })?;
    Ok(Html(rendered))
}

/// Render a full page of upcoming events.
///
/// Basically what the homepage does, but without the rest of the homepage.
async fn get_upcoming_events(
    State(state): State<Arc<AppState>>,
    session: Session,
) -> Result<Html<String>, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    let show_all = is_user_member_of(&state, &user_info, PermissionsGroup::EventsTeam).await;
    let events = query_for_events(&state.db, show_all).await?;
    let is_event_staff = is_user_member_of(&state, &user_info, PermissionsGroup::EventsTeam).await;
    let template = state
        .templates
        .get_template("events/upcoming_events.jinja")?;
    let flashed_messages = flashed_messages::drain_flashed_messages(session).await?;
    let rendered = template.render(context! {
        user_info,
        is_event_staff,
        events,
        flashed_messages
    })?;
    Ok(Html(rendered))
}

#[derive(Debug, Default)]
struct NewEventData {
    name: String,
    description: String,
    banner: String,
    start: String,
    end: String,
}

/// Submit the form to create a new event.
///
/// Event staff only.
async fn post_new_event_form(
    State(state): State<Arc<AppState>>,
    session: Session,
    mut form: Multipart,
) -> Result<Redirect, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    let is_event_staff = is_user_member_of(&state, &user_info, PermissionsGroup::EventsTeam).await;
    if !is_event_staff {
        return Ok(Redirect::to("/"));
    }

    let cid = user_info.unwrap().cid;
    let mut event = NewEventData::default();

    while let Some(field) = form.next_field().await? {
        let name = field.name().ok_or(AppError::MultipartFormGet)?.to_string();
        match name.as_str() {
            "name" => {
                event.name = field.text().await?;
            }
            "description" => {
                event.description = field.text().await?;
            }
            "banner" => {
                event.banner = field.text().await?;
            }
            "banner_file" => {
                let new_uuid = Uuid::new_v4();
                let file_name = field
                    .file_name()
                    .ok_or(AppError::MultipartFormGet)?
                    .to_string();
                let file_data = field.bytes().await?;
                if file_data.is_empty() {
                    continue;
                }
                let new_file_name = format!("{new_uuid}_{file_name}");
                let write_path = FilePath::new("./assets").join(&new_file_name);
                debug!("Writing new file to assets dir as part of event creation: {new_file_name}");
                std::fs::write(write_path, file_data)?;
                event.banner = format!("{}/assets/{new_file_name}", &state.config.hosted_domain);
                // If someone uploads a banner and supplies a remote URL, then whether they get
                // the remote URL or the uploaded is undefined. That's okay for now.
            }
            "start" => {
                event.start = field.text().await?;
            }
            "end" => {
                event.end = field.text().await?;
            }
            _ => {}
        }
    }
    let start = js_timestamp_to_utc(&event.start, "UTC")?;
    let end = js_timestamp_to_utc(&event.end, "UTC")?;

    let mut tx = begin_write(&state.db).await?;
    let result = sqlx::query(sql::CREATE_EVENT)
        .bind(cid)
        .bind(&event.name)
        .bind(start)
        .bind(end)
        .bind(event.description)
        .bind(event.banner)
        .execute(&mut *tx)
        .await?;
    sqlx::query(sql::INSERT_DEFAULT_EVENT_CIC_POSITIONS)
        .bind(result.last_insert_rowid())
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    record_log(
        format!(
            "{cid} created new event {}: \"{}\"",
            result.last_insert_rowid(),
            &event.name
        ),
        &state.db,
        true,
    )
    .await?;
    Ok(Redirect::to(&format!(
        "/events/{}",
        result.last_insert_rowid()
    )))
}

// NOTE: opportunity for some minor speed improvements here by not loading
// controller records twice for each controller assigned to an event.

/// Render the full page for a single event, including controls for signup.
async fn page_event(
    State(state): State<Arc<AppState>>,
    session: Session,
    Path(id): Path<u32>,
) -> Result<Response, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    let event: Option<Event> = sqlx::query_as(sql::GET_EVENT)
        .bind(id)
        .fetch_optional(&state.db)
        .await?;
    let event = match event {
        Some(e) => e,
        None => {
            flashed_messages::push_flashed_message(
                session,
                flashed_messages::MessageLevel::Error,
                "Event not found",
            )
            .await?;
            return Ok(Redirect::to("/").into_response());
        }
    };

    let not_staff_redirect =
        reject_if_not_in(&state, &user_info, PermissionsGroup::EventsTeam).await;
    if !event.published {
        // only event staff can see unpublished events
        if let Some(redirect) = not_staff_redirect {
            return Ok(redirect.into_response());
        }
    }

    let user_controller: Option<Controller> = match &user_info {
        Some(info) => {
            sqlx::query_as(sql::GET_CONTROLLER_BY_CID)
                .bind(info.cid)
                .fetch_optional(&state.db)
                .await?
        }
        None => None,
    };

    let positions_raw = {
        let mut p: Vec<EventPosition> = sqlx::query_as(sql::GET_EVENT_POSITIONS)
            .bind(event.id)
            .fetch_all(&state.db)
            .await?;
        p.sort_by(|a, b| a.name.partial_cmp(&b.name).unwrap());
        p
    };
    let positions = event_positions_extra(&positions_raw, &state.db).await?;
    let cic_positions = event_cic_positions_extra(event.id, &state.db).await?;
    let certs = load_controller_certs(&state.db, &state.config.training.certifications).await?;
    let registrations =
        event_registrations_extra(event.id, &positions_raw, &cic_positions, &certs, &state.db)
            .await?;
    let any_pools = any_category_pools(&registrations);
    let all_controllers: Vec<Controller> = sqlx::query_as(sql::GET_ALL_CONTROLLERS_ON_ROSTER)
        .fetch_all(&state.db)
        .await?;
    let all_controllers: Vec<(u32, String)> = all_controllers
        .iter()
        .map(|controller| (controller.cid, format_controller_option(controller, &certs)))
        .sorted_by(|a, b| a.1.cmp(&b.1))
        .collect();
    // the Set position dialog is in every viewer's page, so only staff get the sign-ups
    let signup_controllers = if not_staff_redirect.is_none() {
        signup_options(&registrations, &all_controllers)
    } else {
        Vec::new()
    };
    let enroute_splits: Vec<sql::EnrouteSectorSplit> =
        sqlx::query_as(sql::GET_ALL_ENROUTE_SECTOR_SPLITS)
            .fetch_all(&state.db)
            .await?;
    let assigned_split: Option<sql::EnrouteSectorSplit> =
        sqlx::query_as(sql::GET_EVENT_ENROUTE_SECTOR_SPLIT)
            .bind(event.id)
            .fetch_optional(&state.db)
            .await?;

    let template = state.templates.get_template("events/event.jinja")?;
    let self_register: Option<EventRegistration> = if let Some(user_info) = &user_info {
        sqlx::query_as(sql::GET_EVENT_REGISTRATION_FOR)
            .bind(id)
            .bind(user_info.cid)
            .fetch_optional(&state.db)
            .await?
    } else {
        None
    };
    let self_assigned = user_info.as_ref().is_some_and(|info| {
        positions_raw.iter().any(|p| p.cid == Some(info.cid))
            || cic_positions.iter().any(|p| p.cid == Some(info.cid))
    });

    let flashed_messages = flashed_messages::drain_flashed_messages(session).await?;
    let rendered = template.render(context! {
        user_info,
        event,
        positions,
        cic_positions,
        positions_raw,
        position_categories => POSITION_CATEGORIES,
        registrations,
        any_pools,
        all_controllers,
        signup_controllers,
        enroute_splits,
        assigned_split,
        self_register,
        self_assigned,
        is_on_roster => user_controller.map(|c| c.is_on_roster).unwrap_or_default(),
        is_event_staff => not_staff_redirect.is_none(),
        event_not_over =>  Utc::now() < event.end,
        cic_category_max_length => CIC_CATEGORY_MAX_LENGTH,
        flashed_messages,
    })?;
    Ok(Html(rendered).into_response())
}

#[derive(Serialize)]
struct EventPositionDisplay {
    id: u32,
    name: String,
    category: String,
    cid: Option<u32>,
    controller: String,
}

/// Supply event positions with the controller's name, if set.
async fn event_positions_extra(
    positions: &[EventPosition],
    db: &Pool<Sqlite>,
) -> Result<Vec<EventPositionDisplay>, AppError> {
    let mut ret = Vec::with_capacity(positions.len());
    for position in positions {
        if let Some(pos_cid) = position.cid {
            let controller: Option<Controller> = sqlx::query_as(sql::GET_CONTROLLER_BY_CID)
                .bind(pos_cid)
                .fetch_optional(db)
                .await?;
            if let Some(controller) = controller {
                ret.push(EventPositionDisplay {
                    id: position.id,
                    name: position.name.clone(),
                    category: position.category.clone(),
                    cid: Some(controller.cid),
                    controller: format_controller_name(&controller),
                });
                continue;
            }
        }
        ret.push(EventPositionDisplay {
            id: position.id,
            name: position.name.clone(),
            category: position.category.clone(),
            cid: None,
            controller: "unassigned".to_string(),
        });
    }
    ret.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(ret)
}

#[derive(Serialize)]
struct EventCicPositionDisplay {
    id: u32,
    category: String,
    cid: Option<u32>,
    controller: String,
}

/// Supply the event's CIC positions with the controller's name, if set.
async fn event_cic_positions_extra(
    event_id: u32,
    db: &Pool<Sqlite>,
) -> Result<Vec<EventCicPositionDisplay>, AppError> {
    let positions: Vec<EventCicPosition> = sqlx::query_as(sql::GET_EVENT_CIC_POSITIONS)
        .bind(event_id)
        .fetch_all(db)
        .await?;
    let mut ret = Vec::with_capacity(positions.len());
    for position in positions {
        let controller: Option<Controller> = match position.cid {
            Some(cid) => {
                sqlx::query_as(sql::GET_CONTROLLER_BY_CID)
                    .bind(cid)
                    .fetch_optional(db)
                    .await?
            }
            None => None,
        };
        ret.push(EventCicPositionDisplay {
            id: position.id,
            category: position.category,
            cid: controller.as_ref().map(|c| c.cid),
            controller: match &controller {
                Some(c) => format_controller_name(c),
                None => "unassigned".to_string(),
            },
        });
    }
    Ok(ret)
}

#[derive(Serialize)]
struct EventRegistrationDisplay {
    controller: String,
    name: String,
    rating: String,
    cid: u32,
    /// On the roster as a visitor.
    is_visitor: bool,
    /// Best cert held in each position group.
    certs: Vec<CertSummary>,
    choice_1: String,
    choice_2: String,
    choice_3: String,
    /// Categories chosen as "Any <category>", by choice rank
    any_choices: [Option<String>; 3],
    notes: String,
    is_assigned: bool,
    withdrawn_at: Option<DateTime<Utc>>,
}

/// Name of a registration choice, which is either a position or "Any <category>".
fn registration_choice_name(
    position_id: u32,
    any_category: Option<&str>,
    positions: &[EventPosition],
) -> String {
    match any_category {
        Some(category) => format!("Any {category}"),
        None => positions
            .iter()
            .find(|pos| pos.id == position_id)
            .map(|pos| pos.name.clone())
            .unwrap_or_default(),
    }
}

/// Supply event registration data with controller and position names.
///
/// Includes controllers who withdrew, sorted after the active sign-ups.
async fn event_registrations_extra(
    event_id: u32,
    positions: &[EventPosition],
    cic_positions: &[EventCicPositionDisplay],
    certs: &ControllerCerts,
    db: &Pool<Sqlite>,
) -> Result<Vec<EventRegistrationDisplay>, AppError> {
    let registrations: Vec<EventRegistration> =
        sqlx::query_as(sql::GET_EVENT_REGISTRATIONS_WITH_WITHDRAWN)
            .bind(event_id)
            .fetch_all(db)
            .await?;
    let mut ret = Vec::with_capacity(registrations.len());

    for registration in &registrations {
        let c_1 = registration_choice_name(
            registration.choice_1,
            registration.choice_1_any.as_deref(),
            positions,
        );
        let c_2 = registration_choice_name(
            registration.choice_2,
            registration.choice_2_any.as_deref(),
            positions,
        );
        let c_3 = registration_choice_name(
            registration.choice_3,
            registration.choice_3_any.as_deref(),
            positions,
        );
        let controller_db: Option<Controller> = sqlx::query_as(sql::GET_CONTROLLER_BY_CID)
            .bind(registration.cid)
            .fetch_optional(db)
            .await?;
        let (name, rating) = match controller_db {
            Some(ref c) => (
                format!(
                    "{} {} ({})",
                    c.first_name,
                    c.last_name,
                    match c.operating_initials.as_ref() {
                        Some(oi) => oi,
                        None => "??",
                    },
                ),
                ControllerRating::try_from(c.rating)
                    .map(|r| r.as_str())
                    .unwrap_or("")
                    .to_string(),
            ),
            None => ("???".to_string(), String::new()),
        };
        let controller = match controller_db {
            Some(_) => format!("{name} - {rating}"),
            None => name.clone(),
        };
        let notes = match registration.notes.as_ref() {
            Some(s) => s.clone(),
            None => String::new(),
        };
        ret.push(EventRegistrationDisplay {
            controller,
            name,
            rating,
            cid: controller_db.as_ref().map(|c| c.cid).unwrap_or_default(),
            is_visitor: controller_db.as_ref().is_some_and(is_visitor),
            certs: certs.get(&registration.cid).cloned().unwrap_or_default(),
            choice_1: c_1,
            choice_2: c_2,
            choice_3: c_3,
            any_choices: [
                registration.choice_1_any.clone(),
                registration.choice_2_any.clone(),
                registration.choice_3_any.clone(),
            ],
            notes,
            is_assigned: if let Some(record) = controller_db {
                positions.iter().any(|p| p.cid == Some(record.cid))
                    || cic_positions.iter().any(|p| p.cid == Some(record.cid))
            } else {
                false
            },
            withdrawn_at: registration.withdrawn_at,
        });
    }

    Ok(ret)
}

#[derive(Serialize)]
struct AnyPoolEntry {
    controller: String,
    cid: u32,
    /// Which of their choices this was
    rank: usize,
    is_assigned: bool,
}

/// Group the controllers who chose "Any <category>" by category,
/// ordered by how highly they ranked it. Withdrawn sign-ups are left out.
fn any_category_pools(
    registrations: &[EventRegistrationDisplay],
) -> HashMap<&'static str, Vec<AnyPoolEntry>> {
    POSITION_CATEGORIES
        .iter()
        .map(|&category| {
            let entries = registrations
                .iter()
                .filter(|registration| registration.withdrawn_at.is_none())
                .filter_map(|registration| {
                    let rank = registration
                        .any_choices
                        .iter()
                        .position(|choice| choice.as_deref() == Some(category))?
                        + 1;
                    Some(AnyPoolEntry {
                        controller: registration.controller.clone(),
                        cid: registration.cid,
                        rank,
                        is_assigned: registration.is_assigned,
                    })
                })
                .sorted_by(|a, b| {
                    a.rank
                        .cmp(&b.rank)
                        .then_with(|| a.controller.cmp(&b.controller))
                })
                .collect();
            (category, entries)
        })
        .collect()
}

/// Download the event's details, positions, and sign-ups as a CSV.
///
/// Event staff only.
async fn get_event_export_csv(
    State(state): State<Arc<AppState>>,
    session: Session,
    Path(id): Path<u32>,
) -> Result<Response, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    if let Some(redirect) = reject_if_not_in(&state, &user_info, PermissionsGroup::EventsTeam).await
    {
        return Ok(redirect.into_response());
    }
    let event: Option<Event> = sqlx::query_as(sql::GET_EVENT)
        .bind(id)
        .fetch_optional(&state.db)
        .await?;
    let event = match event {
        Some(e) => e,
        None => {
            flashed_messages::push_flashed_message(
                session,
                flashed_messages::MessageLevel::Error,
                "Event not found",
            )
            .await?;
            return Ok(Redirect::to("/").into_response());
        }
    };

    let positions_raw: Vec<EventPosition> = sqlx::query_as(sql::GET_EVENT_POSITIONS)
        .bind(event.id)
        .fetch_all(&state.db)
        .await?;
    let positions = event_positions_extra(&positions_raw, &state.db).await?;
    let cic_positions = event_cic_positions_extra(event.id, &state.db).await?;
    let certs = load_controller_certs(&state.db, &state.config.training.certifications).await?;
    let registrations =
        event_registrations_extra(event.id, &positions_raw, &cic_positions, &certs, &state.db)
            .await?;
    let link = format!(
        "{}/events/{}",
        state.config.hosted_domain.trim_end_matches('/'),
        event.id
    );
    let csv = event_csv(&event, &link, &positions, &cic_positions, &registrations);

    let slug = event
        .name
        .to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty())
        .join("-");
    let file_name = format!(
        "{}-{}.csv",
        if slug.is_empty() { "event" } else { &slug },
        event.start.format("%Y-%m-%d")
    );
    Ok((
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8".to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{file_name}\""),
            ),
        ],
        csv,
    )
        .into_response())
}

/// Lay out an event as CSV for opening in a spreadsheet.
///
/// The event's details come first as label/value rows, followed by
/// a table of its positions and a table of its sign-ups.
fn event_csv(
    event: &Event,
    link: &str,
    positions: &[EventPositionDisplay],
    cic_positions: &[EventCicPositionDisplay],
    registrations: &[EventRegistrationDisplay],
) -> String {
    let zulu = |time: &DateTime<Utc>| time.format("%Y-%m-%d %H%Mz").to_string();
    let cic_name = |position: &EventCicPositionDisplay| format!("{} CIC", position.category);
    let category_order = |category: &str| {
        ["Enroute", "TRACON", "Local"]
            .iter()
            .position(|c| *c == category)
            .unwrap_or(usize::MAX)
    };

    let mut rows: Vec<Vec<String>> = vec![
        vec!["Event".into(), event.name.clone()],
        vec!["Link".into(), link.to_string()],
        vec!["Start".into(), zulu(&event.start)],
        vec!["End".into(), zulu(&event.end)],
        vec![],
        vec!["Positions".into()],
        vec![
            "Category".into(),
            "Position".into(),
            "Controller".into(),
            "CID".into(),
        ],
    ];
    for position in cic_positions {
        rows.push(vec![
            "CIC".into(),
            cic_name(position),
            match position.cid {
                Some(_) => position.controller.clone(),
                None => String::new(),
            },
            position.cid.map(|cid| cid.to_string()).unwrap_or_default(),
        ]);
    }
    for position in positions
        .iter()
        .sorted_by_key(|p| (category_order(&p.category), &p.name))
    {
        rows.push(vec![
            position.category.clone(),
            position.name.clone(),
            match position.cid {
                Some(_) => position.controller.clone(),
                None => String::new(),
            },
            position.cid.map(|cid| cid.to_string()).unwrap_or_default(),
        ]);
    }

    rows.push(vec![]);
    rows.push(vec!["Sign-ups".into()]);
    rows.push(
        [
            "Controller",
            "CID",
            "Rating",
            "Visitor",
            "Certs",
            "Choice 1",
            "Choice 2",
            "Choice 3",
            "Notes",
            "Assigned",
            "Withdrawn",
        ]
        .map(String::from)
        .to_vec(),
    );
    for registration in registrations {
        let assigned = cic_positions
            .iter()
            .filter(|p| p.cid == Some(registration.cid))
            .map(cic_name)
            .chain(
                positions
                    .iter()
                    .filter(|p| p.cid == Some(registration.cid))
                    .map(|p| p.name.clone()),
            )
            .join(", ");
        rows.push(vec![
            registration.name.clone(),
            registration.cid.to_string(),
            registration.rating.clone(),
            if registration.is_visitor { "Yes" } else { "No" }.into(),
            registration.certs.iter().join(", "),
            registration.choice_1.clone(),
            registration.choice_2.clone(),
            registration.choice_3.clone(),
            registration.notes.clone(),
            assigned,
            registration
                .withdrawn_at
                .as_ref()
                .map(zulu)
                .unwrap_or_default(),
        ]);
    }

    // the BOM gets Excel to read the file as UTF-8
    let mut csv = String::from('\u{feff}');
    for row in rows {
        csv.push_str(&row.iter().map(|field| csv_field(field)).join(","));
        csv.push_str("\r\n");
    }
    csv
}

/// Escape a value for a CSV field.
///
/// Names and notes are user-supplied, so anything a spreadsheet would
/// treat as a formula is prefixed with `'` to keep it as plain text.
fn csv_field(value: &str) -> String {
    let value = if value.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        format!("'{value}")
    } else {
        value.to_string()
    };
    if value.contains([',', '"', '\r', '\n']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value
    }
}

#[derive(Debug, Default)]
struct UpdatedEventData {
    name: String,
    description: String,
    published: bool,
    banner: String,
    start: String,
    end: String,
}

/// Submit a form to update an event, and redirect back to the same page.
///
/// Event staff only.
async fn post_edit_event_form(
    State(state): State<Arc<AppState>>,
    session: Session,
    Path(id): Path<u32>,
    mut form: Multipart,
) -> Result<Redirect, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    if let Some(redirect) = reject_if_not_in(&state, &user_info, PermissionsGroup::EventsTeam).await
    {
        return Ok(redirect);
    }

    let event: Option<Event> = sqlx::query_as(sql::GET_EVENT)
        .bind(id)
        .fetch_optional(&state.db)
        .await?;
    if event.is_none() {
        return Ok(Redirect::to("/"));
    }

    let cid = user_info.unwrap().cid;
    let mut event = UpdatedEventData::default();

    while let Some(field) = form.next_field().await? {
        let name = field.name().ok_or(AppError::MultipartFormGet)?.to_string();
        match name.as_str() {
            "name" => {
                event.name = field.text().await?;
            }
            "description" => {
                event.description = field.text().await?;
            }
            "published" => {
                event.published = true;
            }
            "banner" => {
                event.banner = field.text().await?;
            }
            "banner_file" => {
                let new_uuid = Uuid::new_v4();
                let file_name = field
                    .file_name()
                    .ok_or(AppError::MultipartFormGet)?
                    .to_string();
                let file_data = field.bytes().await?;
                if file_data.is_empty() {
                    continue;
                }
                let new_file_name = format!("{new_uuid}_{file_name}");
                let write_path = FilePath::new("./assets").join(&new_file_name);
                debug!("Writing new file to assets dir as part of event update: {new_file_name}");
                std::fs::write(write_path, file_data)?;
                event.banner = format!("{}/assets/{new_file_name}", &state.config.hosted_domain);
                // If someone uploads a banner and supplies a remote URL, then whether they get
                // the remote URL or the uploaded is undefined. That's okay for now.
            }
            "start" => {
                event.start = field.text().await?;
            }
            "end" => {
                event.end = field.text().await?;
            }
            _ => {}
        }
    }

    let start = js_timestamp_to_utc(&event.start, "UTC")?;
    let end = js_timestamp_to_utc(&event.end, "UTC")?;

    sqlx::query(sql::UPDATE_EVENT)
        .bind(id)
        .bind(event.name)
        .bind(event.published)
        .bind(start)
        .bind(end)
        .bind(event.description)
        .bind(event.banner)
        .execute(&state.db)
        .await?;
    record_log(format!("{cid} edited event {id}"), &state.db, true).await?;
    Ok(Redirect::to(&format!("/events/{id}")))
}

/// API endpoint to delete an event.
///
/// Event staff only.
async fn api_delete_event(
    State(state): State<Arc<AppState>>,
    session: Session,
    Path(id): Path<u32>,
) -> Result<StatusCode, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    if !is_user_member_of(&state, &user_info, PermissionsGroup::EventsTeam).await {
        return Ok(StatusCode::FORBIDDEN);
    }
    let event: Option<Event> = sqlx::query_as(sql::GET_EVENT)
        .bind(id)
        .fetch_optional(&state.db)
        .await?;
    if event.is_some() {
        let mut tx = begin_write(&state.db).await?;
        sqlx::query(sql::DELETE_EVENT_REGISTRATIONS_FOR)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        sqlx::query(sql::DELETE_EVENT_POSITIONS_FOR)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        sqlx::query(sql::DELETE_EVENT_CIC_POSITIONS_FOR)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        sqlx::query(sql::DELETE_EVENT_ENROUTE_SECTOR_SPLIT)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        sqlx::query(sql::DELETE_EVENT)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;

        record_log(
            format!("{} deleted event {id}", user_info.unwrap().cid),
            &state.db,
            true,
        )
        .await?;
        flashed_messages::push_flashed_message(
            session,
            flashed_messages::MessageLevel::Info,
            "Event deleted",
        )
        .await?;
        Ok(StatusCode::OK)
    } else {
        Ok(StatusCode::NOT_FOUND)
    }
}

#[derive(Deserialize)]
struct RegisterForm {
    choice_1: String,
    choice_2: String,
    choice_3: String,
    notes: String,
}

/// Create or update a controller's registration for an event.
async fn upsert_registration(
    db: &Pool<Sqlite>,
    event_id: u32,
    cid: u32,
    choices: &[RegistrationChoice; 3],
    notes: &str,
) -> sqlx::Result<()> {
    let [c_1, c_2, c_3] = choices;
    sqlx::query(sql::UPSERT_EVENT_REGISTRATION)
        .bind(event_id)
        .bind(cid)
        .bind(c_1.position())
        .bind(c_2.position())
        .bind(c_3.position())
        .bind(notes)
        .bind(c_1.any_category())
        .bind(c_2.any_category())
        .bind(c_3.any_category())
        .execute(db)
        .await?;
    Ok(())
}

/// Submit a form to register for an event or update a registration.
async fn post_register_for_event(
    State(state): State<Arc<AppState>>,
    session: Session,
    Path(id): Path<u32>,
    Form(register_data): Form<RegisterForm>,
) -> Result<Redirect, AppError> {
    let event: Option<Event> = sqlx::query_as(sql::GET_EVENT)
        .bind(id)
        .fetch_optional(&state.db)
        .await?;
    if event.is_none() {
        return Ok(Redirect::to("/events"));
    }
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    let cid = if let Some(user_info) = user_info {
        user_info.cid
    } else {
        return Ok(Redirect::to(&format!("/events/{id}")));
    };

    let positions: Vec<EventPosition> = sqlx::query_as(sql::GET_EVENT_POSITIONS)
        .bind(id)
        .fetch_all(&state.db)
        .await?;
    let choices = [
        RegistrationChoice::parse(&register_data.choice_1, &positions),
        RegistrationChoice::parse(&register_data.choice_2, &positions),
        RegistrationChoice::parse(&register_data.choice_3, &positions),
    ];

    // upsert the registration
    let notes = if register_data.notes.len() > 500 {
        &register_data.notes[0..500]
    } else {
        &register_data.notes
    };
    upsert_registration(&state.db, id, cid, &choices, notes).await?;
    let [c_1, c_2, c_3] = &choices;
    record_log(
        format!("{cid} registered for event {id}: {c_1} {c_2} {c_3}"),
        &state.db,
        true,
    )
    .await?;

    Ok(Redirect::to(&format!("/events/{id}")))
}

/// Outcome of a controller trying to remove themselves from an event.
#[derive(Debug, PartialEq)]
enum Withdrawal {
    /// Their registration is now marked as withdrawn.
    Withdrawn,
    /// They're assigned to a position, so nothing changed.
    Assigned,
    /// They had no active registration to withdraw.
    NotRegistered,
}

/// Whether the controller is assigned to any of the event's positions, including CIC.
async fn is_assigned_to_event(
    db: &Pool<Sqlite>,
    event_id: u32,
    cid: u32,
) -> Result<bool, AppError> {
    let positions: Vec<EventPosition> = sqlx::query_as(sql::GET_EVENT_POSITIONS)
        .bind(event_id)
        .fetch_all(db)
        .await?;
    if positions.iter().any(|p| p.cid == Some(cid)) {
        return Ok(true);
    }
    let cic_positions: Vec<EventCicPosition> = sqlx::query_as(sql::GET_EVENT_CIC_POSITIONS)
        .bind(event_id)
        .fetch_all(db)
        .await?;
    Ok(cic_positions.iter().any(|p| p.cid == Some(cid)))
}

/// Mark a controller's registration as withdrawn.
///
/// The registration is kept, choices and all, so event staff can see who dropped
/// out and when. Controllers assigned to a position can't withdraw; an Events
/// Coordinator has to take them off the position first.
async fn withdraw_registration(
    db: &Pool<Sqlite>,
    event_id: u32,
    cid: u32,
) -> Result<Withdrawal, AppError> {
    if is_assigned_to_event(db, event_id, cid).await? {
        return Ok(Withdrawal::Assigned);
    }
    let result = sqlx::query(sql::WITHDRAW_EVENT_REGISTRATION)
        .bind(event_id)
        .bind(cid)
        .bind(Utc::now())
        .execute(db)
        .await?;
    Ok(if result.rows_affected() == 0 {
        Withdrawal::NotRegistered
    } else {
        Withdrawal::Withdrawn
    })
}

/// Withdraw the controller from an event, unless they're assigned to a position.
async fn api_register_unregister(
    State(state): State<Arc<AppState>>,
    session: Session,
    Path(id): Path<u32>,
) -> Result<StatusCode, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    let cid = if let Some(user_info) = user_info {
        user_info.cid
    } else {
        return Ok(StatusCode::UNAUTHORIZED);
    };
    match withdraw_registration(&state.db, id, cid).await? {
        Withdrawal::Withdrawn => {
            record_log(
                format!("{cid} withdrew their registration to event {id}"),
                &state.db,
                true,
            )
            .await?;
            Ok(StatusCode::ACCEPTED)
        }
        Withdrawal::NotRegistered => Ok(StatusCode::ACCEPTED),
        Withdrawal::Assigned => {
            record_log(
                format!("{cid} tried to withdraw from event {id} while assigned to a position"),
                &state.db,
                true,
            )
            .await?;
            push_flashed_message(
                session,
                MessageLevel::Error,
                "You're assigned to a position in this event, so you can't remove yourself. \
                Contact an Events Coordinator to be removed.",
            )
            .await?;
            Ok(StatusCode::CONFLICT)
        }
    }
}

#[derive(Deserialize)]
struct AddPositionForm {
    name: String,
    category: String,
}

/// Submit a form to add a new position to the event.
async fn post_add_position(
    State(state): State<Arc<AppState>>,
    session: Session,
    Path(id): Path<u32>,
    Form(new_position_data): Form<AddPositionForm>,
) -> Result<Redirect, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    if let Some(redirect) = reject_if_not_in(&state, &user_info, PermissionsGroup::EventsTeam).await
    {
        return Ok(redirect);
    }
    if new_position_data.name.is_empty() {
        flashed_messages::push_flashed_message(
            session,
            flashed_messages::MessageLevel::Error,
            "Must specify a value",
        )
        .await?;
        return Ok(Redirect::to(&format!("/events/{id}")));
    }

    let event: Option<Event> = sqlx::query_as(sql::GET_EVENT)
        .bind(id)
        .fetch_optional(&state.db)
        .await?;
    if event.is_some() {
        let name = new_position_data.name.to_uppercase();

        // don't allow position duplicates
        let existing: Vec<EventPosition> = sqlx::query_as(sql::GET_EVENT_POSITIONS)
            .bind(id)
            .fetch_all(&state.db)
            .await?;
        if !existing.iter().any(|position| {
            position.name == name && position.category == new_position_data.category
        }) {
            record_log(
                format!(
                    "{} adding {}/{} to event {id}",
                    user_info.unwrap().cid,
                    &new_position_data.category,
                    &name,
                ),
                &state.db,
                true,
            )
            .await?;
            sqlx::query(sql::INSERT_EVENT_POSITION)
                .bind(id)
                .bind(new_position_data.name.to_uppercase())
                .bind(&new_position_data.category)
                .execute(&state.db)
                .await?;
        }
        Ok(Redirect::to(&format!("/events/{id}")))
    } else {
        Ok(Redirect::to("/"))
    }
}

/// Delete a position from the event.
async fn post_delete_position(
    State(state): State<Arc<AppState>>,
    session: Session,
    Path((id, pos_id)): Path<(u32, u32)>,
) -> Result<Redirect, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    if let Some(redirect) = reject_if_not_in(&state, &user_info, PermissionsGroup::EventsTeam).await
    {
        return Ok(redirect);
    }

    let event: Option<Event> = sqlx::query_as(sql::GET_EVENT)
        .bind(id)
        .fetch_optional(&state.db)
        .await?;
    if event.is_some() {
        // need to clear out any existing registrations that are using that position
        let mut tx = begin_write(&state.db).await?;
        sqlx::query(sql::CLEAR_REGISTRATIONS_FOR_POSITION_1)
            .bind(pos_id)
            .execute(&mut *tx)
            .await?;
        sqlx::query(sql::CLEAR_REGISTRATIONS_FOR_POSITION_2)
            .bind(pos_id)
            .execute(&mut *tx)
            .await?;
        sqlx::query(sql::CLEAR_REGISTRATIONS_FOR_POSITION_3)
            .bind(pos_id)
            .execute(&mut *tx)
            .await?;
        sqlx::query(sql::DELETE_EVENT_POSITION)
            .bind(pos_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        record_log(
            format!(
                "{} removed position {pos_id} from {id}",
                user_info.unwrap().cid,
            ),
            &state.db,
            true,
        )
        .await?;
        flashed_messages::push_flashed_message(
            session,
            flashed_messages::MessageLevel::Info,
            "Position deleted",
        )
        .await?;
        Ok(Redirect::to(&format!("/events/{id}")))
    } else {
        Ok(Redirect::to("/"))
    }
}

#[derive(Deserialize)]
struct SetPositionForm {
    position_id: u32,
    controller: u32,
    /// From the sign-ups dropdown.
    signup: Option<u32>,
    controller_cid: Option<String>,
}

/// The controller picked in a staff assignment dialog's on-roster or
/// sign-ups dropdown, where 0 means nothing was picked in that one.
fn picked_controller(on_roster: u32, signup: Option<u32>) -> Option<u32> {
    [Some(on_roster), signup]
        .into_iter()
        .flatten()
        .find(|&cid| cid != 0)
}

/// Return a controller record, possibly creating it with VATUSA info.
async fn controller_by_cid(db: &Pool<Sqlite>, cid: u32) -> Result<u32, AppError> {
    let controller: Option<Controller> = sqlx::query_as(sql::GET_CONTROLLER_BY_CID)
        .bind(cid)
        .fetch_optional(db)
        .await?;
    if controller.is_some() {
        return Ok(cid);
    }
    // retrieve unknown controller info
    let info = get_controller_info(cid, None).await?;
    // insert in DB
    sqlx::query(sql::INSERT_USER_SIMPLE)
        .bind(cid)
        .bind(&info.first_name)
        .bind(&info.last_name)
        .bind(info.rating)
        .bind(&info.facility)
        .execute(db)
        .await?;
    Ok(cid)
}

/// Set a controller (or no-one) for a position.
async fn post_set_position(
    State(state): State<Arc<AppState>>,
    session: Session,
    Path(id): Path<u32>,
    Form(new_position_data): Form<SetPositionForm>,
) -> Result<Redirect, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    if let Some(redirect) = reject_if_not_in(&state, &user_info, PermissionsGroup::EventsTeam).await
    {
        return Ok(redirect);
    }

    let event: Option<Event> = sqlx::query_as(sql::GET_EVENT)
        .bind(id)
        .fetch_optional(&state.db)
        .await?;
    if event.is_some() {
        let picked = picked_controller(new_position_data.controller, new_position_data.signup);
        let cid = if picked.is_some() {
            picked
        } else if let Some(new_cid) = new_position_data.controller_cid {
            if new_cid.is_empty() {
                None
            } else {
                let new_cid = new_cid.parse()?;
                Some(controller_by_cid(&state.db, new_cid).await?)
            }
        } else {
            None
        };
        sqlx::query(sql::UPDATE_EVENT_POSITION_CONTROLLER)
            .bind(new_position_data.position_id)
            .bind(cid)
            .execute(&state.db)
            .await?;
        record_log(
            format!(
                "{} updated event {id} position {} to cid {}",
                user_info.unwrap().cid,
                new_position_data.position_id,
                cid.unwrap_or_default()
            ),
            &state.db,
            true,
        )
        .await?;
        Ok(Redirect::to(&format!("/events/{id}")))
    } else {
        Ok(Redirect::to("/"))
    }
}

#[derive(Deserialize)]
struct AddCicPositionForm {
    category: String,
}

/// Add a new CIC position to the event.
async fn post_add_cic_position(
    State(state): State<Arc<AppState>>,
    session: Session,
    Path(id): Path<u32>,
    Form(new_cic_position_data): Form<AddCicPositionForm>,
) -> Result<Redirect, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    if let Some(redirect) = reject_if_not_in(&state, &user_info, PermissionsGroup::EventsTeam).await
    {
        return Ok(redirect);
    }
    let event: Option<Event> = sqlx::query_as(sql::GET_EVENT)
        .bind(id)
        .fetch_optional(&state.db)
        .await?;
    if event.is_none() {
        return Ok(Redirect::to("/"));
    }

    let category = new_cic_position_data.category.trim();
    if category.is_empty() || category.chars().count() > CIC_CATEGORY_MAX_LENGTH {
        flashed_messages::push_flashed_message(
            session,
            flashed_messages::MessageLevel::Error,
            &format!("CIC category must be 1-{CIC_CATEGORY_MAX_LENGTH} characters"),
        )
        .await?;
        return Ok(Redirect::to(&format!("/events/{id}")));
    }

    // don't allow category duplicates
    let existing: Vec<EventCicPosition> = sqlx::query_as(sql::GET_EVENT_CIC_POSITIONS)
        .bind(id)
        .fetch_all(&state.db)
        .await?;
    if let Some(duplicate) = existing
        .iter()
        .find(|position| position.category.eq_ignore_ascii_case(category))
    {
        flashed_messages::push_flashed_message(
            session,
            flashed_messages::MessageLevel::Error,
            &format!("There's already a CIC position for {}", duplicate.category),
        )
        .await?;
        return Ok(Redirect::to(&format!("/events/{id}")));
    }

    sqlx::query(sql::INSERT_EVENT_CIC_POSITION)
        .bind(id)
        .bind(category)
        .execute(&state.db)
        .await?;
    record_log(
        format!(
            "{} added {category} CIC position to event {id}",
            user_info.unwrap().cid
        ),
        &state.db,
        true,
    )
    .await?;
    Ok(Redirect::to(&format!("/events/{id}")))
}

/// Delete a CIC position from the event.
async fn post_delete_cic_position(
    State(state): State<Arc<AppState>>,
    session: Session,
    Path((id, pos_id)): Path<(u32, u32)>,
) -> Result<Redirect, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    if let Some(redirect) = reject_if_not_in(&state, &user_info, PermissionsGroup::EventsTeam).await
    {
        return Ok(redirect);
    }
    let result = sqlx::query(sql::DELETE_EVENT_CIC_POSITION)
        .bind(id)
        .bind(pos_id)
        .execute(&state.db)
        .await?;
    if result.rows_affected() == 0 {
        return Ok(Redirect::to(&format!("/events/{id}")));
    }
    record_log(
        format!(
            "{} removed CIC position {pos_id} from event {id}",
            user_info.unwrap().cid
        ),
        &state.db,
        true,
    )
    .await?;
    flashed_messages::push_flashed_message(
        session,
        flashed_messages::MessageLevel::Info,
        "CIC position deleted",
    )
    .await?;
    Ok(Redirect::to(&format!("/events/{id}")))
}

#[derive(Deserialize)]
struct SetCicPositionForm {
    position_id: u32,
    controller: u32,
    /// From the sign-ups dropdown.
    signup: Option<u32>,
}

/// Set a controller (or no-one) as a CIC. They don't need to have signed up.
async fn post_set_cic_position(
    State(state): State<Arc<AppState>>,
    session: Session,
    Path(id): Path<u32>,
    Form(cic_position_data): Form<SetCicPositionForm>,
) -> Result<Redirect, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    if let Some(redirect) = reject_if_not_in(&state, &user_info, PermissionsGroup::EventsTeam).await
    {
        return Ok(redirect);
    }
    let event: Option<Event> = sqlx::query_as(sql::GET_EVENT)
        .bind(id)
        .fetch_optional(&state.db)
        .await?;
    if event.is_none() {
        return Ok(Redirect::to("/"));
    }

    let cid = picked_controller(cic_position_data.controller, cic_position_data.signup);
    sqlx::query(sql::UPDATE_EVENT_CIC_POSITION_CONTROLLER)
        .bind(id)
        .bind(cic_position_data.position_id)
        .bind(cid)
        .execute(&state.db)
        .await?;
    record_log(
        format!(
            "{} updated event {id} CIC position {} to cid {}",
            user_info.unwrap().cid,
            cic_position_data.position_id,
            cid.unwrap_or_default()
        ),
        &state.db,
        true,
    )
    .await?;
    Ok(Redirect::to(&format!("/events/{id}")))
}

#[derive(Debug, Deserialize)]
struct NoShowForm {
    cid: u32,
    notes: String,
}

/// Record a no-show entry.
async fn post_no_show(
    State(state): State<Arc<AppState>>,
    session: Session,
    Path(id): Path<u32>,
    Form(no_show_form): Form<NoShowForm>,
) -> Result<Redirect, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    if let Some(redirect) = reject_if_not_in(&state, &user_info, PermissionsGroup::EventsTeam).await
    {
        return Ok(redirect);
    }
    let user_info = user_info.unwrap();
    let event: Option<Event> = sqlx::query_as(sql::GET_EVENT)
        .bind(id)
        .fetch_optional(&state.db)
        .await?;
    if event.is_none() {
        return Ok(Redirect::to("/"));
    }
    sqlx::query(sql::CREATE_NEW_NO_SHOW_ENTRY)
        .bind(no_show_form.cid)
        .bind(user_info.cid)
        .bind("event")
        .bind(Utc::now())
        .bind(format!("Event {id}: {}", no_show_form.notes))
        .execute(&state.db)
        .await?;
    record_log(
        format!(
            "{} submitted a no-show event record for {} for event {id}",
            user_info.cid, no_show_form.cid
        ),
        &state.db,
        true,
    )
    .await?;

    push_flashed_message(session, MessageLevel::Success, "Added no show entry").await?;
    Ok(Redirect::to(&format!("/events/{id}")))
}

#[derive(Debug, Deserialize)]
struct AssignEventEnrouteSectorSplitForm {
    split_id: u32,
    split_name: String,
}

async fn post_assign_event_enroute_sector_split(
    State(state): State<Arc<AppState>>,
    session: Session,
    Path(id): Path<u32>,
    Form(form): Form<AssignEventEnrouteSectorSplitForm>,
) -> Result<Redirect, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    if let Some(redirect) = reject_if_not_in(&state, &user_info, PermissionsGroup::EventsTeam).await
    {
        return Ok(redirect);
    }

    sqlx::query(sql::UPSERT_EVENT_ENROUTE_SECTOR_SPLIT)
        .bind(id)
        .bind(form.split_id)
        .execute(&state.db)
        .await?;

    let cid = user_info
        .map(|i| i.cid.to_string())
        .unwrap_or("UNKNOWN_CID".to_string());
    record_log(
        format!(
            "{} assigned enroute sector split {} to event {}",
            cid, form.split_name, id
        ),
        &state.db,
        true,
    )
    .await?;

    flashed_messages::push_flashed_message(
        session,
        flashed_messages::MessageLevel::Info,
        &format!(
            "Assigned enroute sector split {} to event {}",
            form.split_name, id
        ),
    )
    .await?;
    Ok(Redirect::to(&format!("/events/{id}")))
}

async fn post_remove_event_enroute_sector_split(
    State(state): State<Arc<AppState>>,
    session: Session,
    Path(id): Path<u32>,
) -> Result<Redirect, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    if let Some(redirect) = reject_if_not_in(&state, &user_info, PermissionsGroup::EventsTeam).await
    {
        return Ok(redirect);
    }

    sqlx::query(sql::DELETE_EVENT_ENROUTE_SECTOR_SPLIT)
        .bind(id)
        .execute(&state.db)
        .await?;

    let cid = user_info
        .map(|i| i.cid.to_string())
        .unwrap_or("UNKNOWN_CID".to_string());
    record_log(
        format!(
            "{} removed enroute sector split assignment from event {id}",
            cid
        ),
        &state.db,
        true,
    )
    .await?;

    flashed_messages::push_flashed_message(
        session,
        flashed_messages::MessageLevel::Info,
        "Removed enroute sector split assignment",
    )
    .await?;
    Ok(Redirect::to(&format!("/events/{id}")))
}

/// This file's routes and templates.
pub fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/events/upcoming", get(snippet_get_upcoming_events))
        .route(
            "/events",
            get(get_upcoming_events)
                .post(post_new_event_form)
                .layer(DefaultBodyLimit::disable()), // no upload limit on this endpoint
        )
        .route(
            "/events/{id}",
            get(page_event)
                .delete(api_delete_event)
                .post(post_edit_event_form)
                .layer(DefaultBodyLimit::disable()), // no upload limit on this endpoint
        )
        .route("/events/{id}/export.csv", get(get_event_export_csv))
        .route("/events/{id}/register", post(post_register_for_event))
        .route("/events/{id}/unregister", post(api_register_unregister))
        .route("/events/{id}/add_position", post(post_add_position))
        .route(
            "/events/{id}/delete_position/{pos_id}",
            post(post_delete_position),
        )
        .route("/events/{id}/set_position", post(post_set_position))
        .route("/events/{id}/set_cic_position", post(post_set_cic_position))
        .route("/events/{id}/add_cic_position", post(post_add_cic_position))
        .route(
            "/events/{id}/delete_cic_position/{pos_id}",
            post(post_delete_cic_position),
        )
        .route("/events/{id}/no_show", post(post_no_show))
        .route(
            "/events/{id}/assign_enroute_sector_split",
            post(post_assign_event_enroute_sector_split),
        )
        .route(
            "/events/{id}/remove_enroute_sector_split",
            post(post_remove_event_enroute_sector_split),
        )
}

#[cfg(test)]
mod tests {
    use super::{RegistrationChoice::*, *};
    use sqlx::{Executor, sqlite::SqlitePoolOptions};

    async fn test_db() -> Pool<Sqlite> {
        let db = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        db.execute(sql::CREATE_TABLES).await.unwrap();
        for cid in [1, 2] {
            sqlx::query(sql::INSERT_USER_SIMPLE)
                .bind(cid)
                .bind("First")
                .bind(format!("Last{cid}"))
                .bind(1)
                .bind("ZDV")
                .execute(&db)
                .await
                .unwrap();
        }
        db
    }

    /// Create an event with the default CIC positions, like `post_new_event_form` does.
    async fn create_event(db: &Pool<Sqlite>) -> u32 {
        let result = sqlx::query(sql::CREATE_EVENT)
            .bind(1)
            .bind("Test event")
            .bind(Utc::now())
            .bind(Utc::now())
            .bind("")
            .bind("")
            .execute(db)
            .await
            .unwrap();
        let id = result.last_insert_rowid() as u32;
        sqlx::query(sql::INSERT_DEFAULT_EVENT_CIC_POSITIONS)
            .bind(id)
            .execute(db)
            .await
            .unwrap();
        id
    }

    async fn register(db: &Pool<Sqlite>, event_id: u32, cid: u32) {
        register_with(db, event_id, cid, [Empty, Empty, Empty]).await;
    }

    async fn register_with(
        db: &Pool<Sqlite>,
        event_id: u32,
        cid: u32,
        choices: [RegistrationChoice; 3],
    ) {
        upsert_registration(db, event_id, cid, &choices, "")
            .await
            .unwrap();
    }

    async fn add_position(db: &Pool<Sqlite>, event_id: u32, name: &str, category: &str) -> u32 {
        sqlx::query(sql::INSERT_EVENT_POSITION)
            .bind(event_id)
            .bind(name)
            .bind(category)
            .execute(db)
            .await
            .unwrap()
            .last_insert_rowid() as u32
    }

    async fn event_positions(db: &Pool<Sqlite>, event_id: u32) -> Vec<EventPosition> {
        sqlx::query_as(sql::GET_EVENT_POSITIONS)
            .bind(event_id)
            .fetch_all(db)
            .await
            .unwrap()
    }

    async fn set_cic(db: &Pool<Sqlite>, event_id: u32, position_id: u32, cid: Option<u32>) {
        sqlx::query(sql::UPDATE_EVENT_CIC_POSITION_CONTROLLER)
            .bind(event_id)
            .bind(position_id)
            .bind(cid)
            .execute(db)
            .await
            .unwrap();
    }

    async fn active_registration(
        db: &Pool<Sqlite>,
        event_id: u32,
        cid: u32,
    ) -> Option<EventRegistration> {
        sqlx::query_as(sql::GET_EVENT_REGISTRATION_FOR)
            .bind(event_id)
            .bind(cid)
            .fetch_optional(db)
            .await
            .unwrap()
    }

    /// The certifications from the example config.
    fn configured_certs() -> Vec<String> {
        [
            "GC T2 ASE",
            "GC T1",
            "LC T2 ASE",
            "LC T1",
            "APP T2 GJT",
            "APP T2 ASE",
            "APP T1",
            "ENR T2",
        ]
        .map(String::from)
        .to_vec()
    }

    async fn add_cert(db: &Pool<Sqlite>, cid: u32, name: &str, value: &str) {
        sqlx::query(sql::CREATE_CERTIFICATION)
            .bind(cid)
            .bind(name)
            .bind(value)
            .bind(Utc::now())
            .bind(1)
            .execute(db)
            .await
            .unwrap();
    }

    /// Put the controller on the roster as a visitor from another facility.
    async fn make_visitor(db: &Pool<Sqlite>, cid: u32) {
        sqlx::query("UPDATE controller SET home_facility='ZAB', is_on_roster=TRUE WHERE cid=$1")
            .bind(cid)
            .execute(db)
            .await
            .unwrap();
    }

    fn cert_labels(certs: &[CertSummary]) -> Vec<String> {
        certs.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn test_parse_cert_tier() {
        assert_eq!(parse_cert_tier("GC T1"), Some(("GC", 1)));
        assert_eq!(parse_cert_tier("APP T2 GJT"), Some(("APP", 2)));
        assert_eq!(parse_cert_tier("  LC   t2  "), Some(("LC", 2)));
        assert_eq!(parse_cert_tier("APP GJT T2"), Some(("APP", 2)));
        assert_eq!(parse_cert_tier("TMU"), None);
        assert_eq!(parse_cert_tier("T1"), None);
        assert_eq!(parse_cert_tier("CTR T2X"), None);
        assert_eq!(parse_cert_tier("CTR T+1"), None);
        assert_eq!(parse_cert_tier("CTR T"), None);
        assert_eq!(parse_cert_tier(""), None);
    }

    #[test]
    fn test_summarize_certs_highest_tier() {
        let certs = summarize_certs(
            &configured_certs(),
            [
                ("GC T2 ASE", "certified"),
                ("GC T1", "certified"),
                ("LC T2 ASE", "certified"),
                ("LC T1", "training"),
                ("APP T1", "none"),
            ],
        );
        assert_eq!(cert_labels(&certs), ["GC T1", "LC T2"]);
    }

    #[test]
    fn test_summarize_certs_t2_only() {
        // groups follow the config's order, not the order they're held in
        let certs = summarize_certs(
            &configured_certs(),
            [
                ("ENR T2", "certified"),
                ("APP T2 GJT", "certified"),
                ("GC T2 ASE", "certified"),
            ],
        );
        assert_eq!(cert_labels(&certs), ["GC T2", "APP T2", "ENR T2"]);
    }

    #[test]
    fn test_summarize_certs_solo() {
        // a solo still counts, and outranks a certified lower tier
        let certs = summarize_certs(
            &configured_certs(),
            [("LC T2 ASE", "certified"), ("LC T1", "solo")],
        );
        assert_eq!(cert_labels(&certs), ["LC T1 solo"]);
        assert!(certs[0].solo);

        // certified beats solo at the same tier, whichever comes first
        for held in [
            [("APP T2 GJT", "solo"), ("APP T2 ASE", "certified")],
            [("APP T2 ASE", "certified"), ("APP T2 GJT", "solo")],
        ] {
            let certs = summarize_certs(&configured_certs(), held);
            assert_eq!(cert_labels(&certs), ["APP T2"]);
            assert!(!certs[0].solo);
        }
    }

    #[test]
    fn test_summarize_certs_none() {
        assert!(summarize_certs(&configured_certs(), []).is_empty());
        assert!(
            summarize_certs(
                &configured_certs(),
                [("GC T1", "training"), ("LC T1", "none"), ("GC T2 ASE", "")],
            )
            .is_empty()
        );
        assert!(summarize_certs(&[], [("GC T1", "certified")]).is_empty());
    }

    #[test]
    fn test_summarize_certs_odd_names() {
        let configured = [
            "  GC   T1 ",
            "lc t2 ase",
            "TMU",
            "T1",
            "APP GJT T2",
            "APP T10",
            "CTR T2X",
            "",
        ]
        .map(String::from);
        let certs = summarize_certs(
            &configured,
            [
                ("  GC   T1 ", "certified"),
                ("lc t2 ase", "certified"),
                ("TMU", "certified"),
                ("T1", "certified"),
                ("APP T10", "certified"),
                ("APP GJT T2", "certified"),
                ("CTR T2X", "certified"),
                // not in the config
                ("ENR T1", "certified"),
                ("GC T1", "solo"),
            ],
        );
        assert_eq!(cert_labels(&certs), ["GC T1", "lc T2", "APP T2"]);
    }

    #[test]
    fn test_format_controller_option() {
        let mut controller = Controller {
            id: 1,
            cid: 1,
            first_name: "Will".to_string(),
            last_name: "Mullaney".to_string(),
            email: String::new(),
            operating_initials: Some("WM".to_string()),
            rating: 5,
            status: String::new(),
            discord_id: None,
            home_facility: "ZDV".to_string(),
            is_on_roster: true,
            roles: String::new(),
            join_date: None,
            loa_until: None,
        };
        let certs = ControllerCerts::from([(
            1,
            summarize_certs(
                &configured_certs(),
                [("GC T1", "certified"), ("LC T1", "solo")],
            ),
        )]);
        assert_eq!(
            format_controller_option(&controller, &certs),
            "Will Mullaney (WM) - C1 [GC T1, LC T1 solo]"
        );
        assert_eq!(
            format_controller_option(&controller, &HashMap::new()),
            "Will Mullaney (WM) - C1"
        );

        controller.home_facility = "ZAB".to_string();
        assert_eq!(
            format_controller_option(&controller, &certs),
            "Will Mullaney (WM) - C1 (V) [GC T1, LC T1 solo]"
        );

        // only on-roster controllers are visitors
        controller.is_on_roster = false;
        assert_eq!(
            format_controller_option(&controller, &HashMap::new()),
            "Will Mullaney (WM) - C1"
        );
    }

    #[test]
    fn test_signup_options() {
        fn signup(cid: u32, controller: &str, withdrawn: bool) -> EventRegistrationDisplay {
            EventRegistrationDisplay {
                controller: controller.to_string(),
                name: String::new(),
                rating: String::new(),
                cid,
                is_visitor: false,
                certs: Vec::new(),
                choice_1: String::new(),
                choice_2: String::new(),
                choice_3: String::new(),
                any_choices: [None, None, None],
                notes: String::new(),
                is_assigned: false,
                withdrawn_at: withdrawn.then(Utc::now),
            }
        }
        let registrations = [
            signup(3, "Zed Last (ZL) - S2", false),
            signup(1, "Ann Last (AL) - C1", false),
            signup(2, "Withdrew Last (WL) - S3", true),
            signup(4, "Gone Last (GL) - S1", false),
            // registration without a controller record
            signup(0, "???", false),
        ];
        let on_roster = [
            (1, "Ann Last (AL) - C1 (V) [GC T1]".to_string()),
            (2, "Withdrew Last (WL) - S3".to_string()),
            (3, "Zed Last (ZL) - S2".to_string()),
            (5, "Didnt Signup (DS) - S1".to_string()),
        ];
        assert_eq!(
            signup_options(&registrations, &on_roster),
            vec![
                (1, "Ann Last (AL) - C1 (V) [GC T1]".to_string()),
                // left the roster, so no roster label
                (4, "Gone Last (GL) - S1".to_string()),
                (3, "Zed Last (ZL) - S2".to_string()),
            ]
        );
    }

    #[test]
    fn test_picked_controller() {
        assert_eq!(picked_controller(0, None), None);
        assert_eq!(picked_controller(0, Some(0)), None);
        assert_eq!(picked_controller(5, None), Some(5));
        assert_eq!(picked_controller(0, Some(7)), Some(7));
        assert_eq!(picked_controller(5, Some(7)), Some(5));
    }

    #[tokio::test]
    async fn test_registration_visitor_and_certs() {
        let db = test_db().await;
        let event_id = create_event(&db).await;
        register(&db, event_id, 1).await;
        register(&db, event_id, 2).await;
        add_cert(&db, 1, "GC T2 ASE", "certified").await;
        add_cert(&db, 1, "LC T1", "training").await;
        add_cert(&db, 2, "GC T1", "certified").await;
        add_cert(&db, 2, "APP T1", "solo").await;
        make_visitor(&db, 2).await;

        let certs = load_controller_certs(&db, &configured_certs())
            .await
            .unwrap();
        let registrations = event_registrations_extra(event_id, &[], &[], &certs, &db)
            .await
            .unwrap();
        let shown: Vec<_> = registrations
            .iter()
            .map(|r| (r.cid, r.is_visitor, cert_labels(&r.certs)))
            .sorted()
            .collect();
        assert_eq!(
            shown,
            [
                (1, false, vec!["GC T2".to_string()]),
                (
                    2,
                    true,
                    vec!["GC T1".to_string(), "APP T1 solo".to_string()]
                ),
            ]
        );
    }

    #[tokio::test]
    async fn test_new_event_default_cic_positions() {
        let db = test_db().await;
        let event_id = create_event(&db).await;
        let positions = event_cic_positions_extra(event_id, &db).await.unwrap();
        let categories: Vec<_> = positions.iter().map(|p| p.category.as_str()).collect();
        assert_eq!(categories, ["Enroute", "TRACON", "CAB"]);
        assert!(
            positions
                .iter()
                .all(|p| p.cid.is_none() && p.controller == "unassigned")
        );
    }

    #[tokio::test]
    async fn test_cic_position_assignment() {
        let db = test_db().await;
        let event_id = create_event(&db).await;
        register(&db, event_id, 1).await;
        register(&db, event_id, 2).await;
        let position_id = event_cic_positions_extra(event_id, &db).await.unwrap()[0].id;
        set_cic(&db, event_id, position_id, Some(2)).await;

        let positions = event_cic_positions_extra(event_id, &db).await.unwrap();
        assert_eq!(positions[0].cid, Some(2));
        assert_eq!(positions[0].controller, "First Last2 (??)");

        // a CIC counts as assigned in the sign-ups list
        let registrations =
            event_registrations_extra(event_id, &[], &positions, &HashMap::new(), &db)
                .await
                .unwrap();
        let assigned: Vec<_> = registrations
            .iter()
            .map(|r| (r.cid, r.is_assigned))
            .sorted()
            .collect();
        assert_eq!(assigned, [(1, false), (2, true)]);

        // a CIC can't withdraw from the event, and stays on the position
        assert_eq!(
            withdraw_registration(&db, event_id, 2).await.unwrap(),
            Withdrawal::Assigned
        );
        let positions = event_cic_positions_extra(event_id, &db).await.unwrap();
        assert_eq!(positions[0].cid, Some(2));
    }

    #[tokio::test]
    async fn test_cic_position_changes_scoped_to_event() {
        let db = test_db().await;
        let event_1 = create_event(&db).await;
        let event_2 = create_event(&db).await;
        register(&db, event_2, 1).await;
        let other_position = event_cic_positions_extra(event_2, &db).await.unwrap()[0].id;

        // changes through the wrong event don't touch the other event's positions
        set_cic(&db, event_1, other_position, Some(1)).await;
        sqlx::query(sql::DELETE_EVENT_CIC_POSITION)
            .bind(event_1)
            .bind(other_position)
            .execute(&db)
            .await
            .unwrap();
        let positions = event_cic_positions_extra(event_2, &db).await.unwrap();
        assert_eq!(positions.len(), 3);
        assert_eq!(positions[0].cid, None);

        sqlx::query(sql::DELETE_EVENT_CIC_POSITIONS_FOR)
            .bind(event_1)
            .execute(&db)
            .await
            .unwrap();
        assert!(
            event_cic_positions_extra(event_1, &db)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            event_cic_positions_extra(event_2, &db).await.unwrap().len(),
            3
        );
    }

    #[tokio::test]
    async fn test_registration_choice_parse() {
        let db = test_db().await;
        let event_1 = create_event(&db).await;
        let event_2 = create_event(&db).await;
        let position = add_position(&db, event_1, "DEN_APP", "TRACON").await;
        let other_event_position = add_position(&db, event_2, "DEN_TWR", "Local").await;
        let positions = event_positions(&db, event_1).await;

        let parse = |value: &str| RegistrationChoice::parse(value, &positions);
        assert_eq!(parse("0"), Empty);
        assert_eq!(parse(""), Empty);
        assert_eq!(parse("junk"), Empty);
        assert_eq!(parse(&position.to_string()), Position(position));
        assert_eq!(parse(&other_event_position.to_string()), Empty);
        assert_eq!(parse("any:Enroute"), Any("Enroute"));
        assert_eq!(parse("any:TRACON"), Any("TRACON"));
        assert_eq!(parse("any:Local"), Any("Local"));
        assert_eq!(parse("any:tracon"), Empty);
        assert_eq!(parse("any:CAB"), Empty);
    }

    #[tokio::test]
    async fn test_registration_choice_slot_holds_one_kind() {
        let db = test_db().await;
        let event_id = create_event(&db).await;
        let position = add_position(&db, event_id, "DEN_APP", "TRACON").await;
        let get = || async {
            sqlx::query_as::<_, EventRegistration>(sql::GET_EVENT_REGISTRATION_FOR)
                .bind(event_id)
                .bind(1)
                .fetch_one(&db)
                .await
                .unwrap()
        };

        register_with(&db, event_id, 1, [Any("TRACON"), Position(position), Empty]).await;
        let registration = get().await;
        assert_eq!(registration.choice_1, 0);
        assert_eq!(registration.choice_1_any.as_deref(), Some("TRACON"));
        assert_eq!(registration.choice_2, position);
        assert_eq!(registration.choice_2_any, None);
        assert_eq!(registration.choice_3_any, None);

        // updating swaps the kinds without leaving the old value behind
        register_with(&db, event_id, 1, [Position(position), Any("Local"), Empty]).await;
        let registration = get().await;
        assert_eq!(registration.choice_1, position);
        assert_eq!(registration.choice_1_any, None);
        assert_eq!(registration.choice_2, 0);
        assert_eq!(registration.choice_2_any.as_deref(), Some("Local"));
    }

    #[tokio::test]
    async fn test_any_category_pools() {
        let db = test_db().await;
        let event_id = create_event(&db).await;
        let enroute = add_position(&db, event_id, "DEN_01_CTR", "Enroute").await;
        register_with(&db, event_id, 1, [Position(enroute), Any("TRACON"), Empty]).await;
        register_with(&db, event_id, 2, [Any("TRACON"), Empty, Any("Local")]).await;
        sqlx::query(sql::INSERT_USER_SIMPLE)
            .bind(3)
            .bind("First")
            .bind("Last3")
            .bind(1)
            .bind("ZDV")
            .execute(&db)
            .await
            .unwrap();
        register_with(&db, event_id, 3, [Any("TRACON"), Empty, Empty]).await;
        withdraw_registration(&db, event_id, 3).await.unwrap();
        sqlx::query(sql::UPDATE_EVENT_POSITION_CONTROLLER)
            .bind(enroute)
            .bind(1)
            .execute(&db)
            .await
            .unwrap();

        let positions = event_positions(&db, event_id).await;
        let registrations =
            event_registrations_extra(event_id, &positions, &[], &HashMap::new(), &db)
                .await
                .unwrap()
                .into_iter()
                .sorted_by_key(|r| r.cid)
                .collect::<Vec<_>>();
        let choices: Vec<_> = registrations
            .iter()
            .map(|r| [r.choice_1.as_str(), &r.choice_2, &r.choice_3])
            .collect();
        assert_eq!(
            choices,
            [
                ["DEN_01_CTR", "Any TRACON", ""],
                ["Any TRACON", "", "Any Local"],
                ["Any TRACON", "", ""]
            ]
        );

        let pools = any_category_pools(&registrations);
        let pool = |category| -> Vec<_> {
            pools[category]
                .iter()
                .map(|e| (e.cid, e.rank, e.is_assigned))
                .collect()
        };
        assert_eq!(pool("Enroute"), []);
        // ordered by rank, controllers already on a position are marked,
        // and withdrawn controllers are left out
        assert_eq!(pool("TRACON"), [(2, 1, false), (1, 2, true)]);
        assert_eq!(pool("Local"), [(2, 3, false)]);
    }

    #[tokio::test]
    async fn test_withdraw_keeps_registration() {
        let db = test_db().await;
        let event_id = create_event(&db).await;
        let position_id = add_position(&db, event_id, "DEN_TWR", "Local").await;
        upsert_registration(
            &db,
            event_id,
            1,
            &[Position(position_id), Empty, Empty],
            "can stay late",
        )
        .await
        .unwrap();

        assert_eq!(
            withdraw_registration(&db, event_id, 1).await.unwrap(),
            Withdrawal::Withdrawn
        );
        // no longer counts as registered, but staff still see what they signed up for
        assert!(active_registration(&db, event_id, 1).await.is_none());
        let positions: Vec<EventPosition> = sqlx::query_as(sql::GET_EVENT_POSITIONS)
            .bind(event_id)
            .fetch_all(&db)
            .await
            .unwrap();
        let registrations =
            event_registrations_extra(event_id, &positions, &[], &HashMap::new(), &db)
                .await
                .unwrap();
        assert_eq!(registrations.len(), 1);
        assert_eq!(registrations[0].choice_1, "DEN_TWR");
        assert_eq!(registrations[0].notes, "can stay late");
        let withdrawn_at = registrations[0].withdrawn_at.expect("marked withdrawn");

        // withdrawing again changes nothing, so the original time is kept
        assert_eq!(
            withdraw_registration(&db, event_id, 1).await.unwrap(),
            Withdrawal::NotRegistered
        );
        let registrations =
            event_registrations_extra(event_id, &positions, &[], &HashMap::new(), &db)
                .await
                .unwrap();
        assert_eq!(registrations[0].withdrawn_at, Some(withdrawn_at));
    }

    #[tokio::test]
    async fn test_assigned_controller_cannot_withdraw() {
        let db = test_db().await;
        let event_id = create_event(&db).await;
        let position_id = add_position(&db, event_id, "DEN_APP", "TRACON").await;
        register(&db, event_id, 1).await;
        sqlx::query(sql::UPDATE_EVENT_POSITION_CONTROLLER)
            .bind(position_id)
            .bind(1)
            .execute(&db)
            .await
            .unwrap();

        assert_eq!(
            withdraw_registration(&db, event_id, 1).await.unwrap(),
            Withdrawal::Assigned
        );
        let registration = active_registration(&db, event_id, 1).await;
        assert!(registration.is_some_and(|r| r.withdrawn_at.is_none()));
        let positions: Vec<EventPosition> = sqlx::query_as(sql::GET_EVENT_POSITIONS)
            .bind(event_id)
            .fetch_all(&db)
            .await
            .unwrap();
        assert_eq!(positions[0].cid, Some(1));

        // being assigned in another event doesn't block withdrawing from this one
        let other_event = create_event(&db).await;
        register(&db, other_event, 1).await;
        assert_eq!(
            withdraw_registration(&db, other_event, 1).await.unwrap(),
            Withdrawal::Withdrawn
        );
    }

    #[tokio::test]
    async fn test_reregister_clears_withdrawal() {
        let db = test_db().await;
        let event_id = create_event(&db).await;
        register(&db, event_id, 1).await;
        withdraw_registration(&db, event_id, 1).await.unwrap();
        assert!(active_registration(&db, event_id, 1).await.is_none());

        register(&db, event_id, 1).await;
        let registration = active_registration(&db, event_id, 1).await;
        assert!(registration.is_some_and(|r| r.withdrawn_at.is_none()));
        let registrations = event_registrations_extra(event_id, &[], &[], &HashMap::new(), &db)
            .await
            .unwrap();
        assert_eq!(registrations.len(), 1);
        assert_eq!(registrations[0].withdrawn_at, None);
    }

    #[tokio::test]
    async fn test_withdrawn_not_registered() {
        let db = test_db().await;
        let event_id = create_event(&db).await;
        register(&db, event_id, 1).await;
        register(&db, event_id, 2).await;
        withdraw_registration(&db, event_id, 1).await.unwrap();

        let active: Vec<EventRegistration> = sqlx::query_as(sql::GET_EVENT_REGISTRATIONS)
            .bind(event_id)
            .fetch_all(&db)
            .await
            .unwrap();
        assert_eq!(active.iter().map(|r| r.cid).collect::<Vec<_>>(), [2]);

        // the sign-ups list keeps them, after the active sign-ups
        let registrations = event_registrations_extra(event_id, &[], &[], &HashMap::new(), &db)
            .await
            .unwrap();
        let listed: Vec<_> = registrations
            .iter()
            .map(|r| (r.cid, r.withdrawn_at.is_some()))
            .collect();
        assert_eq!(listed, [(2, false), (1, true)]);
    }

    #[test]
    fn test_csv_field() {
        assert_eq!(csv_field("DEN_APP"), "DEN_APP");
        assert_eq!(csv_field(""), "");
        assert_eq!(csv_field("late, maybe"), "\"late, maybe\"");
        assert_eq!(csv_field("the \"big\" one"), "\"the \"\"big\"\" one\"");
        assert_eq!(csv_field("line 1\nline 2"), "\"line 1\nline 2\"");
        assert_eq!(csv_field("=HYPERLINK(\"x\")"), "\"'=HYPERLINK(\"\"x\"\")\"");
        assert_eq!(csv_field("-1 hour"), "'-1 hour");
        assert_eq!(csv_field("@here"), "'@here");
    }

    #[tokio::test]
    async fn test_event_csv() {
        let db = test_db().await;
        let event_id = create_event(&db).await;
        let twr = add_position(&db, event_id, "DEN_TWR", "Local").await;
        let app = add_position(&db, event_id, "DEN_APP", "TRACON").await;
        let ctr = add_position(&db, event_id, "DEN_CTR", "Enroute").await;
        sqlx::query(sql::UPDATE_EVENT_POSITION_CONTROLLER)
            .bind(app)
            .bind(1)
            .execute(&db)
            .await
            .unwrap();
        upsert_registration(
            &db,
            event_id,
            1,
            &[Position(app), Position(ctr), Position(twr)],
            "late, maybe",
        )
        .await
        .unwrap();
        upsert_registration(&db, event_id, 2, &[Any("TRACON"), Position(ctr), Empty], "")
            .await
            .unwrap();
        let cic_id = event_cic_positions_extra(event_id, &db).await.unwrap()[0].id;
        set_cic(&db, event_id, cic_id, Some(1)).await;
        sqlx::query(sql::WITHDRAW_EVENT_REGISTRATION)
            .bind(event_id)
            .bind(2)
            .bind("2026-10-30T18:45:00Z".parse::<DateTime<Utc>>().unwrap())
            .execute(&db)
            .await
            .unwrap();
        add_cert(&db, 1, "GC T1", "certified").await;
        add_cert(&db, 1, "LC T1", "solo").await;
        make_visitor(&db, 2).await;

        let positions_raw: Vec<EventPosition> = sqlx::query_as(sql::GET_EVENT_POSITIONS)
            .bind(event_id)
            .fetch_all(&db)
            .await
            .unwrap();
        let positions = event_positions_extra(&positions_raw, &db).await.unwrap();
        let cic_positions = event_cic_positions_extra(event_id, &db).await.unwrap();
        let certs = load_controller_certs(&db, &configured_certs())
            .await
            .unwrap();
        let registrations =
            event_registrations_extra(event_id, &positions_raw, &cic_positions, &certs, &db)
                .await
                .unwrap();
        let event = Event {
            id: event_id,
            published: true,
            name: "Test event".to_string(),
            start: "2026-10-31T23:00:00Z".parse().unwrap(),
            end: "2026-11-01T10:00:00Z".parse().unwrap(),
            description: None,
            image_url: None,
        };

        let csv = event_csv(
            &event,
            "https://example.com/events/1",
            &positions,
            &cic_positions,
            &registrations,
        );
        assert_eq!(
            csv,
            [
                "\u{feff}Event,Test event",
                "Link,https://example.com/events/1",
                "Start,2026-10-31 2300z",
                "End,2026-11-01 1000z",
                "",
                "Positions",
                "Category,Position,Controller,CID",
                "CIC,Enroute CIC,First Last1 (??),1",
                "CIC,TRACON CIC,,",
                "CIC,CAB CIC,,",
                "Enroute,DEN_CTR,,",
                "TRACON,DEN_APP,First Last1 (??),1",
                "Local,DEN_TWR,,",
                "",
                "Sign-ups",
                "Controller,CID,Rating,Visitor,Certs,Choice 1,Choice 2,Choice 3,Notes,Assigned,Withdrawn",
                "First Last1 (??),1,OBS,No,\"GC T1, LC T1 solo\",DEN_APP,DEN_CTR,DEN_TWR,\"late, maybe\",\"Enroute CIC, DEN_APP\",",
                "First Last2 (??),2,OBS,Yes,,Any TRACON,DEN_CTR,,,,2026-10-30 1845z",
                "",
            ]
            .join("\r\n")
        );
    }
}
