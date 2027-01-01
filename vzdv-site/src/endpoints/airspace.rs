//! Endpoints for getting information on the airspace.

use crate::{
    flashed_messages,
    flights::get_relevant_flights,
    shared::{
        AppError, AppState, CacheEntry, SESSION_USER_INFO_KEY, UserInfo, get_all_weather,
        is_user_member_of, record_log, reject_if_not_in, weather_page_airports,
    },
};
use axum::{
    Form, Router,
    extract::{Query, State},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
};
use chrono::Utc;
use indexmap::IndexMap;
use itertools::Itertools;
use minijinja::{Value, context};
use num_format::{Locale, ToFormattedString};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Instant,
};
use tokio::task::JoinSet;
use tower_sessions::Session;
use vatsim_utils::rest_api::get_ratings_times;
use vzdv::{
    GENERAL_HTTP_CLIENT, PermissionsGroup,
    aviation::parse_metar,
    db::begin_write,
    kden::{determine_runway_config, fetch_runway_assignments, wind_components},
    splits::{ConfigSplits, SectorSplit, SectorsConfig},
    sql::EnrouteSectorSplit,
    vatsim::{feed::feed, vatsim_call},
};

/// How far away from the selected airport to show pilots in the pilot glance page.
const GLANCE_DISTANCE: f64 = 20.0;

/// Table of all the airspace's airports.
async fn page_airports(
    State(state): State<Arc<AppState>>,
    session: Session,
) -> Result<Html<String>, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    let template = state.templates.get_template("airspace/airports.jinja")?;
    let airports: Vec<_> = state
        .config
        .airports
        .all
        .iter()
        .sorted_by(|a, b| a.code.cmp(&b.code))
        .collect();
    let rendered = template.render(context! { user_info, airports })?;
    Ok(Html(rendered))
}

/// Table of all airspace-relevant flights.
async fn page_flights(
    State(state): State<Arc<AppState>>,
    session: Session,
) -> Result<Html<String>, AppError> {
    // cache this endpoint's returned data for 15 seconds
    let cache_key = "ONLINE_FLIGHTS_FULL".to_string();
    if let Some(cached) = state.cache.get(&cache_key) {
        let elapsed = Instant::now() - cached.inserted;
        if elapsed.as_secs() < 15 {
            return Ok(Html(cached.data));
        }
        state.cache.invalidate(&cache_key);
    }

    let vatsim_data = feed().v3().await.map_err(AppError::VatsimFeed)?;
    let flights = {
        let all = get_relevant_flights(&state.config, &vatsim_data.pilots);
        let mut flights = HashSet::with_capacity(all.plan_within.len()); // won't be all of them, but might save one allocation
        flights.extend(all.actually_within);
        flights.extend(all.plan_from);
        flights.extend(all.plan_to);
        flights.extend(all.plan_within);
        let flights: Vec<_> = flights
            .iter()
            .cloned()
            .sorted_by(|a, b| a.callsign.cmp(&b.callsign))
            .collect();
        flights
    };

    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    let template = state.templates.get_template("airspace/flights.jinja")?;
    let rendered = template.render(context! { user_info, flights })?;
    state
        .cache
        .insert(cache_key, CacheEntry::new(rendered.clone()));
    Ok(Html(rendered))
}

/// Larger view of the weather.
async fn page_weather(
    State(state): State<Arc<AppState>>,
    session: Session,
) -> Result<Html<String>, AppError> {
    // cache this endpoint's returned data for 5 minutes
    let cache_key = "WEATHER_FULL".to_string();
    if let Some(cached) = state.cache.get(&cache_key) {
        let elapsed = Instant::now() - cached.inserted;
        if elapsed.as_secs() < 300 {
            return Ok(Html(cached.data));
        }
        state.cache.invalidate(&cache_key);
    }

    let mut weather = match get_all_weather(&state).await {
        Ok(weather) => weather,
        Err(_) => {
            return Err(AppError::HttpResponse("METAR API returned an error", 500));
        }
    };
    // the request also has every config airport, for the IDS
    let shown = weather_page_airports(&state);
    weather.retain(|airport| shown.contains(&airport.name));

    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    let template = state.templates.get_template("airspace/weather.jinja")?;
    let rendered = template.render(context! { user_info, weather })?;
    state
        .cache
        .insert(cache_key, CacheEntry::new(rendered.clone()));
    Ok(Html(rendered))
}

/// Form for groups to submit requests for staff-ups.
async fn page_staffing_request(
    State(state): State<Arc<AppState>>,
    session: Session,
) -> Result<Html<String>, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    let flashed_messages = flashed_messages::drain_flashed_messages(session).await?;
    let template = state
        .templates
        .get_template("airspace/staffing_request.jinja")?;
    let rendered = template.render(context! { user_info, flashed_messages })?;
    Ok(Html(rendered))
}

#[derive(Debug, Deserialize)]
struct StaffingRequestForm {
    departure: String,
    dt_start: String,
    pilot_count: i16,
    contact: String,
    arrival: String,
    dt_end: String,
    banner: String,
    organization: String,
    comments: String,
}

/// Submit the staffing request form.
async fn page_staffing_request_post(
    State(state): State<Arc<AppState>>,
    session: Session,
    Form(staffing_request): Form<StaffingRequestForm>,
) -> Result<Redirect, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await.unwrap();
    if let Some(user_info) = user_info {
        let resp = GENERAL_HTTP_CLIENT
            .post(&state.config.discord.webhooks.staffing_request)
            .json(&json!({
                "content": "",
                "embeds": [{
                    "title": "New staffing request",
                    "fields": [
                        {
                            "name": "From",
                            "value": format!("{} {} ({})", user_info.first_name, user_info.last_name, user_info.cid)
                        },
                        {
                            "name": "Departure",
                            "value": staffing_request.departure
                        },
                        {
                            "name": "Arrival",
                            "value": staffing_request.arrival
                        },
                        {
                            "name": "Start time",
                            "value": staffing_request.dt_start
                        },
                        {
                            "name": "End time",
                            "value": staffing_request.dt_end
                        },
                        {
                            "name": "Pilot count",
                            "value": staffing_request.pilot_count
                        },
                        {
                            "name": "Contact",
                            "value": staffing_request.contact
                        },
                        {
                            "name": "Banner",
                            "value": staffing_request.banner
                        },
                        {
                            "name": "Organization",
                            "value": staffing_request.organization
                        },
                        {
                            "name": "Comments",
                            "value": staffing_request.comments
                        }
                    ]
                }]
            }))
            .send()
            .await?;
        record_log(
            format!("{} submitted a staffing request", user_info.cid),
            &state.db,
            true,
        )
        .await?;
        if resp.status().is_success() {
            flashed_messages::push_flashed_message(
                session,
                flashed_messages::MessageLevel::Success,
                "Request submitted",
            )
            .await?;
        } else {
            flashed_messages::push_flashed_message(
                session,
                flashed_messages::MessageLevel::Error,
                "The message could not be processed. You may want to contact the EC (or WM).",
            )
            .await?;
        }
    } else {
        flashed_messages::push_flashed_message(
            session,
            flashed_messages::MessageLevel::Error,
            "You must be logged in to submit a staffing request",
        )
        .await?;
    }
    Ok(Redirect::to("/airspace/staffing_request"))
}

/// Page to show pilot info near an airport.
async fn page_pilot_glance(
    State(state): State<Arc<AppState>>,
    session: Session,
) -> Result<Response, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await.unwrap();
    if user_info.is_none() {
        return Ok(Redirect::to("/").into_response());
    }
    let template = state
        .templates
        .get_template("airspace/pilot_glance.jinja")?;
    let rendered = template.render(context! { user_info })?;
    Ok(Html(rendered).into_response())
}

#[derive(Debug, Serialize)]
struct PilotGlance {
    callsign: String,
    aircraft: String,
    time_piloting: String,
    time_controlling: String,
    transponder: String,
    assigned_transponder: String,
}

/// API endpoint to get pilot data near an airport.
async fn page_pilot_glance_data(
    State(state): State<Arc<AppState>>,
    session: Session,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Response, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await.unwrap();
    if user_info.is_none() {
        return Ok(StatusCode::NOT_FOUND.into_response());
    }
    let airport = match params.get("airport") {
        Some(a) => a.to_uppercase(),
        None => {
            return Ok(StatusCode::NOT_FOUND.into_response());
        }
    };

    // cache this endpoint's returned data for 1 minute
    let cache_key = format!("PILOT_GLANCE-{airport}");
    if let Some(cached) = state.cache.get(&cache_key) {
        let elapsed = Instant::now() - cached.inserted;
        if elapsed.as_secs() < 60 {
            return Ok(Html(cached.data).into_response());
        }
        state.cache.invalidate(&cache_key);
    }

    let airport_info = match vatsim_utils::distance::AIRPORTS_MAP.get(airport.as_str()) {
        Some(info) => info,
        None => {
            return Ok(StatusCode::NOT_FOUND.into_response());
        }
    };
    let data = feed().v3().await.map_err(AppError::VatsimFeed)?;
    let pilots: Vec<_> = data
        .pilots
        .iter()
        .filter(|pilot| {
            vatsim_utils::distance::haversine(
                airport_info.latitude,
                airport_info.longitude,
                pilot.latitude,
                pilot.longitude,
            ) <= GLANCE_DISTANCE
        })
        .collect();

    let mut timing_map = HashMap::new();
    let mut futures = JoinSet::new();
    pilots
        .iter()
        .map(|pilot| pilot.cid)
        .collect::<HashSet<u64>>()
        .iter()
        .for_each(|&cid| {
            futures.spawn(vatsim_call(get_ratings_times(cid)));
        });
    while let Some(res) = futures.join_next().await {
        if let Ok(Ok(data)) = res {
            timing_map.insert(data.id as u64, (data.pilot, data.atc));
        }
    }

    let glance_data: Vec<_> = pilots
        .iter()
        .map(|pilot| {
            let (t_pilot, t_atc) = timing_map.get(&pilot.cid).unwrap_or(&(0.0, 0.0));
            (pilot, t_pilot, t_atc)
        })
        .sorted_by(|(_, time_a, _), (_, time_b, _)| {
            time_a
                .partial_cmp(time_b)
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .map(|(pilot, t_pilot, t_atc)| PilotGlance {
            callsign: pilot.callsign.clone(),
            aircraft: pilot
                .flight_plan
                .as_ref()
                .map(|fp| fp.aircraft.clone())
                .unwrap_or_else(|| String::from("?")),
            time_piloting: (t_pilot.round() as i64).to_formatted_string(&Locale::en),
            time_controlling: (t_atc.round() as i64).to_formatted_string(&Locale::en),
            transponder: pilot.transponder.clone(),
            assigned_transponder: pilot
                .flight_plan
                .as_ref()
                .map(|fp| fp.assigned_transponder.clone())
                .unwrap_or_else(|| pilot.transponder.clone()),
        })
        .collect();

    let template = state
        .templates
        .get_template("airspace/pilot_glance_data.jinja")?;
    let rendered = template.render(context! { user_info, glance_data, airport })?;
    state
        .cache
        .insert(cache_key, CacheEntry::new(rendered.clone()));
    Ok(Html(rendered).into_response())
}

/// Render some inforamtion about KDEN, including current weather, ATIS, and
/// recommended runway selection with head/tail/crosswind components.
async fn page_denver(
    State(state): State<Arc<AppState>>,
    session: Session,
) -> Result<Html<String>, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await.unwrap();
    let template = state.templates.get_template("airspace/kden.jinja")?;
    let rendered = template.render(context! { user_info })?;
    Ok(Html(rendered))
}

#[derive(Debug, Deserialize, Serialize)]
struct RealWorldAtis {
    #[serde(rename = "type")]
    direction: String,
    code: char,
    datis: String,
}

/// Use the FAA Digital ATIS lookup site's API to retrieve the current real world KDEN ATIS.
async fn get_real_world_kden_atis() -> Result<Vec<RealWorldAtis>, AppError> {
    let resp = GENERAL_HTTP_CLIENT
        .get("https://datis.clowd.io/api/KDEN")
        .send()
        .await?;
    if !resp.status().is_success() {
        return Err(AppError::HttpResponse(
            "getting real world KDEN ATIS",
            resp.status().as_u16(),
        ));
    }
    let data = resp.json().await?;
    Ok(data)
}

/// Return an HTML snippet containing information for the parent page.
async fn page_denver_data(
    State(state): State<Arc<AppState>>,
    session: Session,
) -> Result<Html<String>, AppError> {
    // cache this endpoint's returned data for 5 minutes
    let cache_key = "KDEN_INFO".to_string();
    if let Some(cached) = state.cache.get(&cache_key) {
        let elapsed = Instant::now() - cached.inserted;
        if elapsed.as_secs() < 300 {
            return Ok(Html(cached.data));
        }
        state.cache.invalidate(&cache_key);
    }

    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await.unwrap();
    let metar_resp = GENERAL_HTTP_CLIENT
        .get("https://metar.vatsim.net/KDEN")
        .send()
        .await?;
    if !metar_resp.status().is_success() {
        return Err(AppError::HttpResponse(
            "VATSIM METAR API",
            metar_resp.status().as_u16(),
        ));
    }
    let metar = metar_resp.text().await?;
    let weather =
        parse_metar(&metar).map_err(|e| AppError::GenericFallback("parsing METAR for KDEN", e))?;
    // the runway config needs the wind and, as in the IDS, the flight rules
    let runway_config = weather
        .wind
        .zip(weather.conditions)
        .map(|(wind, conditions)| {
            let config = determine_runway_config(wind);
            let (departing, landing) = config.runways(conditions, wind.0);
            (config.name(), departing, landing)
        });
    let real_world = get_real_world_kden_atis().await?;
    let wind_components = weather.wind.map(wind_components).unwrap_or_default();
    let runway_selection = fetch_runway_assignments()
        .await
        .map_err(|e| AppError::GenericFallback("determining recommended runways", e))?;

    let wind = weather.wind.map(|(dir, speed, gust)| {
        let dir = dir as i16 - 10;
        let dir = if dir < 0 {
            360 + dir
        } else if dir > 360 {
            dir - 360
        } else {
            dir
        };
        format!(
            "{} at {}{}",
            dir,
            speed,
            if gust > 0 {
                format!(" gust {}", gust)
            } else {
                String::new()
            }
        )
    });

    let template = state.templates.get_template("airspace/kden_data.jinja")?;
    let rendered = template.render(context! {
        user_info,
        weather,
        wind,
        runway_config => runway_config.map(|c| c.0),
        departing => runway_config.map(|c| c.1),
        landing => runway_config.map(|c| c.2),
        wind_components,
        runway_selection,
        real_world,
    })?;
    state
        .cache
        .insert(cache_key, CacheEntry::new(rendered.clone()));
    Ok(Html(rendered))
}

#[derive(Debug, Deserialize)]
struct SplitQuery {
    split: Option<String>,
}

/// Load the full split configuration (base frequencies/areas plus DB splits).
async fn load_splits_from_db(
    db: &sqlx::SqlitePool,
    base: &SectorsConfig,
) -> Result<ConfigSplits, AppError> {
    let rows: Vec<EnrouteSectorSplit> = sqlx::query_as(vzdv::sql::GET_ALL_ENROUTE_SECTOR_SPLITS)
        .fetch_all(db)
        .await?;
    let mut splits = IndexMap::new();
    for row in rows {
        let split: SectorSplit = serde_json::from_str(&row.config)?;
        splits.insert(row.name, split);
    }
    Ok(ConfigSplits {
        frequencies: base.frequencies.clone(),
        areas: base.areas.clone(),
        splits,
    })
}

/// Return the name of the enroute split assigned to an event happening now, if any.
async fn active_event_split_name(db: &sqlx::SqlitePool) -> Result<Option<String>, AppError> {
    let now = Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let row: Option<(String,)> = sqlx::query_as(vzdv::sql::GET_ACTIVE_EVENT_ENROUTE_SPLIT)
        .bind(&now)
        .bind(&now)
        .fetch_optional(db)
        .await?;
    Ok(row.map(|r| r.0))
}

/// JSON for a `<script type="application/json">` block, marked safe for the template.
///
/// `<`, `>` and `&` can only occur inside JSON strings, where `\u003c`, `\u003e` and
/// `\u0026` mean the same thing, so no value in it can end the script element.
pub fn json_for_script_block<T: Serialize>(value: &T) -> Result<Value, serde_json::Error> {
    let json = serde_json::to_string(value)?
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('&', "\\u0026");
    Ok(Value::from_safe_string(json))
}

/// Map view of configured sector splits.
async fn page_splits(
    State(state): State<Arc<AppState>>,
    session: Session,
    Query(query): Query<SplitQuery>,
) -> Result<Html<String>, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    let can_create_split =
        is_user_member_of(&state, &user_info, PermissionsGroup::EventsTeam).await;
    let splits = load_splits_from_db(&state.db, &state.sectors_config).await?;
    let split_names: Vec<String> = splits.splits.keys().cloned().collect();
    let event_split = active_event_split_name(&state.db).await?;
    // only a saved split's name; anything else (`custom` too) shows the default
    let current_split = match query.split {
        Some(s) if split_names.contains(&s) => s,
        _ => {
            if let Some(event_split) = event_split.clone() {
                event_split
            } else {
                split_names.first().cloned().unwrap_or_default()
            }
        }
    };
    let splits_json = json_for_script_block(&splits)?;
    let carto_key = state.config.airspace_maps.carto_key.clone();
    let flashed_messages = flashed_messages::drain_flashed_messages(session).await?;
    let template = state.templates.get_template("airspace/splits.jinja")?;
    let rendered = template.render(context! {
        user_info,
        can_create_split,
        current_split,
        event_split,
        split_names,
        splits_json,
        geojson_url => crate::static_files::static_url("zdv.geojson".into()),
        flashed_messages,
        carto_key,
    })?;
    Ok(Html(rendered))
}

#[derive(Debug, Deserialize)]
struct SaveSplitForm {
    #[serde(default)]
    name: String,
    #[serde(default)]
    overwrite_name: String,
    config: String,
}

/// Persist the current split configuration to the database.
async fn post_save_split(
    State(state): State<Arc<AppState>>,
    session: Session,
    Form(form): Form<SaveSplitForm>,
) -> Result<Redirect, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    if let Some(redirect) =
        reject_if_not_in(&state, &user_info, vzdv::PermissionsGroup::EventsTeam).await
    {
        return Ok(redirect);
    }
    let new_name = form.name.trim().to_string();
    let overwrite_name = form.overwrite_name.trim().to_string();
    if !new_name.is_empty() && !overwrite_name.is_empty() {
        flashed_messages::push_flashed_message(
            session,
            flashed_messages::MessageLevel::Error,
            "Enter a new split name or choose an existing split to overwrite, not both",
        )
        .await?;
        return Ok(Redirect::to("/airspace/splits"));
    }
    let name = if !overwrite_name.is_empty() {
        overwrite_name
    } else {
        new_name
    };
    if name.is_empty()
        || name.len() > 20
        || name.contains('&')
        || name.contains('?')
        || name.contains('@')
    {
        flashed_messages::push_flashed_message(
            session,
            flashed_messages::MessageLevel::Error,
            "Split name must be 1-20 characters and cannot contain &, ?, or @",
        )
        .await?;
        return Ok(Redirect::to("/airspace/splits"));
    }
    // Ensure the config is valid JSON before saving.
    let _: SectorSplit = serde_json::from_str(&form.config)?;
    sqlx::query(vzdv::sql::UPSERT_ENROUTE_SECTOR_SPLIT)
        .bind(&name)
        .bind(&form.config)
        .execute(&state.db)
        .await?;

    let cid = user_info
        .map(|i| i.cid.to_string())
        .unwrap_or("UNKNOWN_CID".to_string());
    record_log(
        format!("{} saved enroute split '{}'", cid, name),
        &state.db,
        true,
    )
    .await?;
    flashed_messages::push_flashed_message(
        session,
        flashed_messages::MessageLevel::Success,
        &format!("Split '{}' saved", name),
    )
    .await?;
    Ok(Redirect::to(&format!("/airspace/splits?split={}", name)))
}

#[derive(Debug, Deserialize)]
struct DeleteSplitForm {
    name: String,
}

/// Delete an enroute split configuration from the database.
async fn post_delete_split(
    State(state): State<Arc<AppState>>,
    session: Session,
    Form(form): Form<DeleteSplitForm>,
) -> Result<Redirect, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    if let Some(redirect) =
        reject_if_not_in(&state, &user_info, vzdv::PermissionsGroup::EventsTeam).await
    {
        return Ok(redirect);
    }
    let name = form.name.trim();
    if !name.is_empty() {
        let split_id: Option<(u32,)> =
            sqlx::query_as("SELECT id FROM enroute_sector_split WHERE name = $1")
                .bind(name)
                .fetch_optional(&state.db)
                .await?;
        let Some((split_id,)) = split_id else {
            return Ok(Redirect::to("/"));
        };
        let mut tx = begin_write(&state.db).await?;
        // delete from event assignments first
        sqlx::query("DELETE FROM event_enroute_sector_split_assignment WHERE split_id = $1")
            .bind(split_id)
            .execute(&mut *tx)
            .await?;
        // now delete the split
        sqlx::query("DELETE FROM enroute_sector_split WHERE id = $1")
            .bind(split_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        let cid = user_info
            .map(|i| i.cid.to_string())
            .unwrap_or("UNKNOWN_CID".to_string());
        record_log(
            format!("{} deleted enroute split '{}'", cid, name),
            &state.db,
            true,
        )
        .await?;
        flashed_messages::push_flashed_message(
            session,
            flashed_messages::MessageLevel::Success,
            &format!("Split '{}' deleted", name),
        )
        .await?;
    }
    Ok(Redirect::to("/airspace/splits"))
}

/// This file's routes and templates.
pub fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/airspace/airports", get(page_airports))
        .route("/airspace/flights", get(page_flights))
        .route("/airspace/weather", get(page_weather))
        .route("/airspace/staffing_request", get(page_staffing_request))
        .route("/airspace/pilot_glance", get(page_pilot_glance))
        .route("/airspace/pilot_glance/data", get(page_pilot_glance_data))
        .route(
            "/airspace/staffing_request",
            post(page_staffing_request_post),
        )
        .route("/airspace/KDEN", get(page_denver))
        .route("/airspace/KDEN/data", get(page_denver_data))
        .route("/airspace/splits", get(page_splits))
        .route("/airspace/splits/save", post(post_save_split))
        .route("/airspace/splits/delete", post(post_delete_split))
}

#[cfg(test)]
mod tests {
    //! Requests go through the site's whole router and session layers, on the in-memory
    //! DB of the auth tests.

    use super::*;
    use crate::endpoints::auth::tests::TestApp;
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;
    use tower_sessions::SessionManagerLayer;
    use tower_sessions_sqlx_store::SqliteStore;

    /// The site's router with two saved splits, `WEST` first, and its state.
    async fn site() -> (Arc<AppState>, axum::Router) {
        let state = TestApp::new(false).await.state;
        for name in ["WEST", "EAST"] {
            sqlx::query("INSERT INTO enroute_sector_split (name, config) VALUES ($1, $2)")
                .bind(name)
                .bind(r#"{"high":{"17":[1]},"low":{}}"#)
                .execute(&state.db)
                .await
                .unwrap();
        }
        let store = SqliteStore::new(state.db.clone());
        store.migrate().await.unwrap();
        let router =
            crate::load_router(SessionManagerLayer::new(store), &state).with_state(state.clone());
        (state, router)
    }

    /// GET the path as nobody; the status and body.
    async fn get(router: &axum::Router, path: &str) -> (StatusCode, String) {
        let response = router
            .clone()
            .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        (status, String::from_utf8_lossy(&body).into_owned())
    }

    /// The page's current-split block holding this name.
    fn current_split_block(name: &str) -> String {
        format!(r#"<script type="application/json" id="current-split">"{name}"</script>"#)
    }

    /// The page's current-split line, for failure messages.
    fn current_split_line(body: &str) -> &str {
        body.lines()
            .find(|line| line.contains(r#"id="current-split""#))
            .unwrap_or_default()
            .trim()
    }

    const SCRIPT_SPLIT: &str =
        "/airspace/splits?split=%3C%2Fscript%3E%3Cscript%3Ealert(1)%3C%2Fscript%3E";

    /// A `split` that names no saved split shows the default one, so the value is not
    /// in the page at all; a saved split's name is still shown.
    #[tokio::test]
    async fn splits_page_shows_only_saved_split_names() {
        let (_state, router) = site().await;

        let (status, body) = get(&router, SCRIPT_SPLIT).await;
        assert_eq!(status, StatusCode::OK);
        let line = current_split_line(&body);
        assert!(
            !body.contains("<script>alert(1)"),
            "script tag reflected: {line}"
        );
        assert!(
            !body.contains("alert(1)"),
            "the split value is in the page: {line}"
        );
        assert!(
            body.contains(&current_split_block("WEST")),
            "current split is not the default one: {line}"
        );

        let (status, body) = get(&router, "/airspace/splits?split=EAST").await;
        assert_eq!(status, StatusCode::OK);
        assert!(body.contains(&current_split_block("EAST")));

        // `custom` is read from the URL by splits.js itself; the server shows the default
        for path in [
            "/airspace/splits",
            "/airspace/splits?split=custom&config=e30=",
        ] {
            let (status, body) = get(&router, path).await;
            assert_eq!(status, StatusCode::OK, "{path}");
            assert!(body.contains(&current_split_block("WEST")), "{path}");
        }
    }

    /// With an event on now, a `split` that names no saved split shows the event's split.
    #[tokio::test]
    async fn splits_page_falls_back_to_the_event_split() {
        let (state, router) = site().await;
        sqlx::query(
            "INSERT INTO controller (cid, first_name, last_name, email, rating, status, \
             home_facility, is_on_roster, roles) \
             VALUES (1, 'Test', 'User', '', 5, 'active', 'ZDV', TRUE, '')",
        )
        .execute(&state.db)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO event (id, created_by, published, name, start, end) \
             VALUES (1, 1, TRUE, 'Event', '2000-01-01 00:00:00', '2999-01-01 00:00:00')",
        )
        .execute(&state.db)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO event_enroute_sector_split_assignment (event_id, split_id) \
             SELECT 1, id FROM enroute_sector_split WHERE name = 'EAST'",
        )
        .execute(&state.db)
        .await
        .unwrap();

        for path in ["/airspace/splits", SCRIPT_SPLIT] {
            let (status, body) = get(&router, path).await;
            assert_eq!(status, StatusCode::OK, "{path}");
            assert!(
                body.contains(&current_split_block("EAST")),
                "{path}: {}",
                current_split_line(&body)
            );
        }
        let (_, body) = get(&router, "/airspace/splits?split=WEST").await;
        assert!(body.contains(&current_split_block("WEST")));
    }
}
