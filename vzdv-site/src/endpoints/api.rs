//! HTTP endpoint for third-parties to query.

use crate::{
    flights::{OnlineFlights, get_relevant_flights},
    shared::{AppError, AppState, CacheEntry},
};
use axum::{Json, Router, extract::State, routing::get};
use std::{sync::Arc, time::Instant};
use vzdv::vatsim::feed::feed;

/// API endpoint to get the flights JSON data.
async fn api_page_flights(
    State(state): State<Arc<AppState>>,
) -> Result<Json<OnlineFlights>, AppError> {
    // cache this endpoint's returned data for 15 seconds
    let cache_key = "ONLINE_FLIGHTS".to_string();
    if let Some(cached) = state.cache.get(&cache_key) {
        let elapsed = Instant::now() - cached.inserted;
        if elapsed.as_secs() < 15 {
            return Ok(Json(serde_json::from_str(&cached.data)?));
        }
        state.cache.invalidate(&cache_key);
    }

    let data = feed().v3().await.map_err(AppError::VatsimFeed)?;
    let flights = get_relevant_flights(&state.config, &data.pilots);
    let as_str = serde_json::to_string(&flights)?;
    state.cache.insert(cache_key, CacheEntry::new(as_str));

    Ok(Json(flights))
}

/// This file's routes and templates.
pub fn router() -> Router<Arc<AppState>> {
    Router::new().route("/api/flights", get(api_page_flights))
}
