//! Weather and chart lookups for any airport, shown beside the IDS.

use crate::{
    endpoints::ids::{WeatherSummary, roster_access},
    shared::{AppError, AppState, SESSION_USER_INFO_KEY, UserInfo},
};
use anyhow::bail;
use axum::{
    Router,
    extract::{Query, State},
    response::{Html, IntoResponse, Response},
    routing::get,
};
use chrono::{DateTime, TimeDelta, Utc};
use itertools::Itertools;
use log::warn;
use mini_moka::sync::Cache;
use minijinja::context;
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use std::{sync::Arc, time::Duration};
use tower_sessions::Session;
use vzdv::{
    GENERAL_HTTP_CLIENT,
    aviation::{highlight_metar, parse_metar},
    charts::{AirportCharts, ChartCycle, fetch_airport_charts},
    ids::ids_ident,
};

/// How long a looked-up METAR is reused.
const WEATHER_TTL: Duration = Duration::from_secs(120);
/// How long to remember that an airport has no charts.
const MISSING_CHARTS_TTL: TimeDelta = TimeDelta::minutes(10);
/// How often to recheck charts that AviationAPI hasn't moved to the current cycle yet.
const STALE_CHARTS_TTL: TimeDelta = TimeDelta::hours(1);
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(10);

/// Recent lookups, so repeating one doesn't hit the upstream APIs.
pub struct LookupCache {
    weather: Cache<String, Option<WeatherLookup>>,
    charts: Cache<String, CachedCharts>,
}

impl Default for LookupCache {
    fn default() -> Self {
        Self {
            weather: Cache::builder()
                .max_capacity(500)
                .time_to_live(WEATHER_TTL)
                .build(),
            charts: Cache::builder().max_capacity(500).build(),
        }
    }
}

#[derive(Clone)]
struct CachedCharts {
    charts: Option<Arc<AirportCharts>>,
    expires: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize)]
struct WeatherLookup {
    icao: String,
    #[serde(flatten)]
    summary: WeatherSummary,
}

#[derive(Deserialize)]
struct LookupQuery {
    #[serde(default)]
    icao: String,
}

/// Uppercase a typed airport identifier, or `None` if it can't be one.
fn normalize(input: &str) -> Option<String> {
    let ident = input.trim().to_uppercase();
    (ident.chars().all(|c| c.is_ascii_alphanumeric()) && (3..=4).contains(&ident.len()))
        .then_some(ident)
}

/// A looked-up identifier: a typed one, or the IDS identifier of a config
/// airport, which the IDS's airport buttons send and can be shorter, like "1".
fn identifier(state: &AppState, input: &str) -> Option<String> {
    normalize(input).or_else(|| {
        let ident = input.trim().to_uppercase();
        let known = state
            .config
            .airports
            .all
            .iter()
            .any(|airport| ids_ident(&airport.code) == ident);
        known.then_some(ident)
    })
}

/// Identifiers to try, in order: "DEN" is probably KDEN, but could be an FAA
/// identifier like 1V6.
fn candidates(ident: &str) -> Vec<String> {
    if ident.len() == 3 {
        vec![format!("K{ident}"), ident.to_string()]
    } else {
        vec![ident.to_string()]
    }
}

/// A short message in place of a lookup result.
fn message(status: StatusCode, text: &'static str) -> Response {
    (
        status,
        Html(format!("<p class=\"text-warning small mb-0\">{text}</p>")),
    )
        .into_response()
}

/// The response to send if the user can't use the IDS.
async fn denied(session: &Session) -> Result<Option<Response>, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    Ok(roster_access(&user_info).err().map(|status| {
        message(
            status,
            "IDS access requires an active roster membership. Sign in and reload.",
        )
    }))
}

/// One station's current METAR from VATSIM, with spacing normalized.
async fn fetch_metar(ident: &str) -> anyhow::Result<Option<String>> {
    let resp = GENERAL_HTTP_CLIENT
        .get(format!("https://metar.vatsim.net/{ident}"))
        .timeout(LOOKUP_TIMEOUT)
        .send()
        .await?;
    if !resp.status().is_success() {
        bail!("VATSIM METAR API returned status {}", resp.status());
    }
    let text = resp.text().await?;
    // the API matches by prefix, so KDE also returns KDED, KDEH, ...
    Ok(text
        .lines()
        .find(|line| line.split_whitespace().next() == Some(ident))
        .map(|line| line.split_whitespace().join(" ")))
}

/// Summarize a METAR, with the QNH as the altimeter for non-US formats.
fn summarize_metar(metar: &str) -> WeatherSummary {
    let Ok(weather) = parse_metar(metar) else {
        return WeatherSummary {
            raw_metar: Some(metar.to_string()),
            metar_parts: highlight_metar(metar),
            ..Default::default()
        };
    };
    let mut summary = WeatherSummary::new(Some(&weather));
    if summary.altimeter.is_none() {
        summary.altimeter = metar
            .split_whitespace()
            .find(|group| {
                group.len() == 5
                    && group.starts_with('Q')
                    && group[1..].bytes().all(|b| b.is_ascii_digit())
            })
            .map(String::from);
    }
    summary
}

/// Show the current METAR for any airport.
async fn lookup_weather(
    State(state): State<Arc<AppState>>,
    session: Session,
    Query(query): Query<LookupQuery>,
) -> Result<Response, AppError> {
    if let Some(response) = denied(&session).await? {
        return Ok(response);
    }
    let Some(ident) = identifier(&state, &query.icao) else {
        return Ok(message(
            StatusCode::BAD_REQUEST,
            "Enter a 3 or 4 character airport identifier.",
        ));
    };
    let weather = match state.ids_lookups.weather.get(&ident) {
        Some(cached) => cached,
        None => {
            let mut found = None;
            for candidate in candidates(&ident) {
                match fetch_metar(&candidate).await {
                    Ok(Some(metar)) => {
                        found = Some(WeatherLookup {
                            summary: summarize_metar(&metar),
                            icao: candidate,
                        });
                        break;
                    }
                    Ok(None) => {}
                    Err(e) => {
                        warn!("Could not look up the METAR for {candidate}: {e}");
                        return Ok(message(
                            StatusCode::BAD_GATEWAY,
                            "Weather is unavailable right now. Try again shortly.",
                        ));
                    }
                }
            }
            state
                .ids_lookups
                .weather
                .insert(ident.clone(), found.clone());
            found
        }
    };
    let template = state.templates.get_template("ids/_weather_lookup.jinja")?;
    let rendered = template.render(context! { ident, weather })?;
    Ok(Html(rendered).into_response())
}

/// Keep charts until the next cycle, but look again sooner if there were none
/// or AviationAPI hadn't moved to the current cycle yet.
fn charts_expiry(charts: Option<&AirportCharts>, now: DateTime<Utc>) -> DateTime<Utc> {
    let cycle = ChartCycle::containing(now);
    let recheck = match charts {
        None => Some(MISSING_CHARTS_TTL),
        Some(charts) if charts.cycle.is_some_and(|c| c < cycle) => Some(STALE_CHARTS_TTL),
        Some(_) => None,
    };
    recheck.map_or(cycle.end(), |ttl| (now + ttl).min(cycle.end()))
}

/// Show an airport's charts.
async fn lookup_charts(
    State(state): State<Arc<AppState>>,
    session: Session,
    Query(query): Query<LookupQuery>,
) -> Result<Response, AppError> {
    if let Some(response) = denied(&session).await? {
        return Ok(response);
    }
    let Some(ident) = identifier(&state, &query.icao) else {
        return Ok(message(
            StatusCode::BAD_REQUEST,
            "Enter a 3 or 4 character airport identifier.",
        ));
    };
    let now = Utc::now();
    let cached = state
        .ids_lookups
        .charts
        .get(&ident)
        .filter(|cached| now < cached.expires);
    let charts = match cached {
        Some(cached) => cached.charts,
        None => {
            let mut found = None;
            for candidate in candidates(&ident) {
                match fetch_airport_charts(&candidate).await {
                    Ok(Some(charts)) => {
                        found = Some(Arc::new(charts));
                        break;
                    }
                    Ok(None) => {}
                    Err(e) => {
                        warn!("Could not look up charts for {candidate}: {e}");
                        return Ok(message(
                            StatusCode::BAD_GATEWAY,
                            "Charts are unavailable right now. Try again shortly.",
                        ));
                    }
                }
            }
            let expires = charts_expiry(found.as_deref(), now);
            state.ids_lookups.charts.insert(
                ident.clone(),
                CachedCharts {
                    charts: found.clone(),
                    expires,
                },
            );
            found
        }
    };
    let current = ChartCycle::containing(now);
    let cycle = charts.as_ref().and_then(|c| c.cycle);
    let template = state.templates.get_template("ids/_chart_lookup.jinja")?;
    let rendered = template.render(context! {
        ident,
        charts,
        cycle => cycle.unwrap_or(current).ident(),
        awaiting_cycle => cycle.filter(|c| *c < current).map(|_| current.ident()),
    })?;
    Ok(Html(rendered).into_response())
}

/// This file's routes, merged into the IDS router.
pub fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/ids/lookup/weather", get(lookup_weather))
        .route("/ids/lookup/charts", get(lookup_charts))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::endpoints::ids::tests::{
        body_text, register_user, request, session, state, state_where, user,
    };
    use vzdv::charts::{Chart, ChartGroup};

    fn time(text: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(text).unwrap().to_utc()
    }

    fn kden_charts(cycle: Option<ChartCycle>) -> AirportCharts {
        let chart = |name: &str| Chart {
            name: name.to_string(),
            url: format!("https://charts.example/{name}.pdf"),
        };
        AirportCharts {
            ident: "KDEN".into(),
            name: "DENVER INTL".into(),
            location: "DENVER, CO".into(),
            diagrams: vec![chart("AIRPORT DIAGRAM")],
            groups: vec![ChartGroup {
                label: "Arrivals".into(),
                charts: vec![chart("<LANDR> FOUR")],
            }],
            cycle,
        }
    }

    #[test]
    fn identifiers_are_normalized() {
        assert_eq!(normalize(" kden ").as_deref(), Some("KDEN"));
        assert_eq!(normalize("1v6").as_deref(), Some("1V6"));
        for bad in ["", "KD", "KDENX", "KD N", "K/EN", "KDÉN"] {
            assert_eq!(normalize(bad), None, "{bad}");
        }
        assert_eq!(candidates("DEN"), ["KDEN", "DEN"]);
        assert_eq!(candidates("KDEN"), ["KDEN"]);
    }

    #[test]
    fn metars_are_summarized() {
        let us = summarize_metar("KDEN 041853Z 22013G25KT 10SM FEW085 24/07 A3034");
        assert_eq!(us.conditions.as_deref(), Some("VFR"));
        assert_eq!(us.wind.as_deref(), Some("220@13G25"));
        assert_eq!(us.altimeter.as_deref(), Some("30.34"));

        // no flight category from metric visibility; QNH instead of an altimeter
        let metric = summarize_metar("EGLL 041850Z AUTO 29005KT 9999 NCD 19/09 Q1027");
        assert_eq!(metric.conditions, None);
        assert_eq!(metric.wind.as_deref(), Some("290@5"));
        assert_eq!(metric.altimeter.as_deref(), Some("Q1027"));

        // KDEN's report on 2026-09-15 with a space inside its wind group
        let split = summarize_metar(
            "KDEN 151453Z 35005 KT 10SM BKN037 BKN080 14/01 A3032 RMK AO2 SLP203 T01390006 51020",
        );
        assert_eq!(split.conditions.as_deref(), Some("VFR"));
        assert_eq!(split.wind.as_deref(), Some("350@5"));
        assert_eq!(split.altimeter.as_deref(), Some("30.32"));

        // missing values are left out, not assumed
        let no_wind = summarize_metar("K5SM 042211Z AUTO 10SM CLR 15/M04 A3070 RMK AO2");
        assert_eq!(no_wind.wind, None);
        assert_eq!(no_wind.conditions.as_deref(), Some("VFR"));
        assert_eq!(no_wind.altimeter.as_deref(), Some("30.70"));
        let no_visibility =
            summarize_metar("KAJZ 042215Z AUTO 27009KT CLR 29/03 A3028 RMK AO2 T02940034 PWINO");
        assert_eq!(no_visibility.wind.as_deref(), Some("270@9"));
        assert_eq!(no_visibility.conditions, None);
        // a LIFR ceiling settles the flight rules without the visibility
        let lifr = summarize_metar("EGLL 041850Z AUTO 29005KT 9999 BKN002 19/09 Q1027");
        assert_eq!(lifr.conditions.as_deref(), Some("LIFR"));

        let blank = summarize_metar("");
        assert_eq!(blank.wind, None);
        assert_eq!(blank.raw_metar.as_deref(), Some(""));
    }

    /// A variable wind is summarized as VRB; calm and north winds keep
    /// their directions.
    #[test]
    fn variable_winds_are_summarized_as_vrb() {
        for (wind, expected) in [
            ("VRB05KT", "VRB@5"),
            ("VRB05G15KT", "VRB@5G15"),
            ("VRB02KT", "VRB@2"),
            ("00000KT", "000@0"),
            ("36005KT", "360@5"),
        ] {
            let metar = format!("KCOS 081854Z {wind} 10SM FEW120 08/M06 A3044");
            assert_eq!(
                summarize_metar(&metar).wind.as_deref(),
                Some(expected),
                "{metar}"
            );
        }
    }

    #[test]
    fn charts_are_kept_until_the_next_cycle() {
        let now = time("2026-10-04T19:00:00Z");
        let current = ChartCycle::containing(now);
        let previous = ChartCycle::containing(current.start - TimeDelta::days(1));
        assert_eq!(
            charts_expiry(Some(&kden_charts(Some(current))), now),
            time("2026-10-29T09:01:00Z")
        );
        assert_eq!(
            charts_expiry(Some(&kden_charts(None)), now),
            time("2026-10-29T09:01:00Z")
        );
        assert_eq!(
            charts_expiry(Some(&kden_charts(Some(previous))), now),
            now + STALE_CHARTS_TTL
        );
        assert_eq!(charts_expiry(None, now), now + MISSING_CHARTS_TTL);
        // never past the end of the cycle
        let late = time("2026-10-29T09:00:00Z");
        assert_eq!(charts_expiry(None, late), time("2026-10-29T09:01:00Z"));
    }

    #[tokio::test]
    async fn lookups_need_roster_access() {
        let state = state().await;
        for logged_in in [false, true] {
            let session = session();
            if logged_in {
                session
                    .insert(SESSION_USER_INFO_KEY, user(false, true))
                    .await
                    .unwrap();
            }
            for path in [
                "/ids/lookup/weather?icao=KDEN",
                "/ids/lookup/charts?icao=KDEN",
            ] {
                let response = request(&state, &session, path).await;
                assert_eq!(
                    response.status(),
                    if logged_in {
                        StatusCode::FORBIDDEN
                    } else {
                        StatusCode::UNAUTHORIZED
                    }
                );
                assert_eq!(response.headers()["cache-control"], "private, no-store");
                assert!(body_text(response).await.contains("roster membership"));
            }
        }
    }

    async fn roster_session(state: &AppState) -> Session {
        register_user(state, true, "ZDV").await;
        let session = session();
        session
            .insert(SESSION_USER_INFO_KEY, user(true, true))
            .await
            .unwrap();
        session
    }

    #[tokio::test]
    async fn invalid_identifiers_are_rejected() {
        let state = state().await;
        let session = roster_session(&state).await;
        for path in [
            "/ids/lookup/weather?icao=K%3CX",
            "/ids/lookup/charts?icao=",
            "/ids/lookup/charts",
        ] {
            let response = request(&state, &session, path).await;
            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{path}");
            assert!(body_text(response).await.contains("airport identifier"));
        }
    }

    #[tokio::test]
    async fn config_airports_are_looked_up_by_their_ids_identifier() {
        // a config airport whose code is "1"
        let state = state_where(|state| {
            state.config.airports.all.push(vzdv::config::Airport {
                code: "1".into(),
                name: "SHORT CODE".into(),
                ..Default::default()
            });
        })
        .await;
        let session = roster_session(&state).await;
        // its identifier, "1", is too short to type, but its buttons look it up
        assert_eq!(identifier(&state, " 1 ").as_deref(), Some("1"));
        assert_eq!(identifier(&state, "kgxy").as_deref(), Some("KGXY"));
        assert_eq!(identifier(&state, "1v6").as_deref(), Some("1V6"));
        for typed in ["2", "KD", "", "K/EN"] {
            assert_eq!(identifier(&state, typed), None, "{typed}");
        }
        let now = Utc::now();
        state.ids_lookups.charts.insert(
            "1".into(),
            CachedCharts {
                charts: None,
                expires: now + TimeDelta::hours(1),
            },
        );
        state.ids_lookups.weather.insert("1".into(), None);
        let response = request(&state, &session, "/ids/lookup/charts?icao=1").await;
        assert_eq!(response.status(), StatusCode::OK);
        assert!(body_text(response).await.contains("No charts found for 1."));
        let response = request(&state, &session, "/ids/lookup/weather?icao=1").await;
        assert_eq!(response.status(), StatusCode::OK);
        assert!(body_text(response).await.contains("No METAR for 1"));
        let response = request(&state, &session, "/ids/lookup/charts?icao=2").await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn cached_lookups_render() {
        let state = state().await;
        let session = roster_session(&state).await;
        state.ids_lookups.weather.insert(
            "DEN".into(),
            Some(WeatherLookup {
                icao: "KDEN".into(),
                summary: summarize_metar("KDEN 041853Z 22013KT 10SM FEW085 24/07 A3034"),
            }),
        );
        state.ids_lookups.weather.insert("ZZZ".into(), None);
        state.ids_lookups.weather.insert(
            "KCOS".into(),
            Some(WeatherLookup {
                icao: "KCOS".into(),
                summary: summarize_metar("KCOS 041854Z 15017KT 1 1/2SM BR OVC008 A3044"),
            }),
        );
        let html =
            body_text(request(&state, &session, "/ids/lookup/weather?icao=KCOS").await).await;
        assert!(html.contains("IFR"), "{html}");
        assert!(
            html.contains("15017KT <span class=\"metar-ifr\" title=\"IFR\">1 1&#x2f;2SM</span> BR <span class=\"metar-ifr\" title=\"IFR\">OVC008</span> A3044"),
            "{html}"
        );
        let html = body_text(request(&state, &session, "/ids/lookup/weather?icao=den").await).await;
        assert!(html.contains("KDEN 041853Z"), "{html}");
        assert!(html.contains("220@13 · 30.34"), "{html}");
        let html = body_text(request(&state, &session, "/ids/lookup/weather?icao=ZZZ").await).await;
        assert!(html.contains("No METAR for ZZZ"), "{html}");
        state.ids_lookups.weather.insert(
            "COS".into(),
            Some(WeatherLookup {
                icao: "KCOS".into(),
                summary: summarize_metar("KCOS 081854Z VRB05G15KT 10SM FEW120 08/M06 A3044"),
            }),
        );
        let html = body_text(request(&state, &session, "/ids/lookup/weather?icao=COS").await).await;
        assert!(html.contains("VRB@5G15 · 30.44"), "{html}");

        let now = Utc::now();
        let current = ChartCycle::containing(now);
        let previous = ChartCycle::containing(current.start - TimeDelta::days(1));
        for (ident, cycle) in [("KDEN", current), ("DEN", previous)] {
            state.ids_lookups.charts.insert(
                ident.into(),
                CachedCharts {
                    charts: Some(Arc::new(kden_charts(Some(cycle)))),
                    expires: now + TimeDelta::hours(1),
                },
            );
        }
        let html = body_text(request(&state, &session, "/ids/lookup/charts?icao=kden").await).await;
        assert!(html.contains("AIRPORT DIAGRAM.pdf\" target=\"_blank\""));
        assert!(html.contains("&lt;LANDR&gt; FOUR"));
        assert!(html.contains("data-chart-filter"));
        assert!(html.contains(&format!("AIRAC {}", current.ident())));
        assert!(!html.contains("isn't available yet"));
        let html = body_text(request(&state, &session, "/ids/lookup/charts?icao=DEN").await).await;
        assert!(html.contains(&format!("AIRAC {}", previous.ident())));
        assert!(html.contains("isn't available yet"));

        state.ids_lookups.charts.insert(
            "ZZZZ".into(),
            CachedCharts {
                charts: None,
                expires: now + TimeDelta::hours(1),
            },
        );
        let html = body_text(request(&state, &session, "/ids/lookup/charts?icao=ZZZZ").await).await;
        assert!(html.contains("No charts found for ZZZZ"));
    }
}
