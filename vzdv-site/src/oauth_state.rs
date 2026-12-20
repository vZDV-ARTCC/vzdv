//! One-use OAuth `state` values for the VATSIM sign-in and the Discord account link.
//!
//! The page that starts a flow keeps a random value in the user's session and puts it in
//! the link to the provider, which sends it back to the callback. The callback goes on only
//! when the value matches the one this session was given, so a callback link made in someone
//! else's browser (their own `code`) is refused instead of signing in or linking their account.

use crate::shared::AppError;
use tower_sessions::Session;

/// Session key for the VATSIM sign-in's pending state.
pub const VATSIM_STATE_KEY: &str = "OAUTH_STATE_VATSIM";
/// Session key for the Discord account link's pending state.
pub const DISCORD_STATE_KEY: &str = "OAUTH_STATE_DISCORD";

/// The session's pending state for this flow, made and stored first if there isn't one.
///
/// A pending state is reused rather than replaced, so two tabs that started the same flow
/// can both finish it.
pub async fn issue_state(session: &Session, key: &str) -> Result<String, AppError> {
    if let Some(state) = session.get::<String>(key).await? {
        return Ok(state);
    }
    // 122 random bits from a CSPRNG
    let state = uuid::Uuid::new_v4().simple().to_string();
    session.insert(key, &state).await?;
    Ok(state)
}

/// Remove the session's pending state for this flow, and say whether `given` is that state.
///
/// The pending state is removed whatever `given` is, so each state is good for one callback.
/// That also means a plain comparison is enough: nobody gets a second guess at the same value.
pub async fn take_and_check_state(
    session: &Session,
    key: &str,
    given: Option<&str>,
) -> Result<bool, AppError> {
    let pending: Option<String> = session.remove(key).await?;
    Ok(matches!((pending, given), (Some(pending), Some(given)) if pending == given))
}
