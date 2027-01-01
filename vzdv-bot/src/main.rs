//! vZDV Discord bot.

use anyhow::Result;
use base64::{Engine as _, engine::general_purpose};
use clap::Parser;
use log::{debug, error, info, warn};
use sqlx::{Pool, Sqlite};
use std::{path::PathBuf, sync::Arc};
use twilight_gateway::{CloseFrame, Event, Shard, ShardId, error::ReceiveMessageErrorType};
use twilight_http::Client as HttpClient;
use twilight_interactions::command::CreateCommand;
use twilight_model::id::Id;
use vzdv::{config::Config, general_setup, shutdown_signal};

mod commands;
mod events;
mod ntml;
mod tasks;

/// vZDV Discord bot.
#[derive(Parser)]
#[command(version, about, long_about = None)]
struct Cli {
    /// Load the config from a specific file.
    ///
    /// [default: vzdv.toml]
    #[arg(long)]
    config: Option<PathBuf>,

    /// Enable debug logging
    #[arg(short, long)]
    debug: bool,
}

/// Parse a bot ID from the token.
///
/// This function panics instead of returning a Result, as the token
/// must confirm to this layout in order to be valid for Discord.
fn bot_id_from_token(token: &str) -> u64 {
    std::str::from_utf8(
        &general_purpose::STANDARD_NO_PAD
            .decode(token.split('.').next().unwrap())
            .unwrap(),
    )
    .unwrap()
    .parse()
    .unwrap()
}

/// Entrypoint.
#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    let (config, db) = general_setup(cli.debug, "vzdv_bot", cli.config).await;
    let config = Arc::new(config);

    let token = &config.discord.bot_token;
    let bot_id = bot_id_from_token(token);
    let intents = ntml::intents(config.discord.ntml_channel_id());
    if let Some(channel) = config.discord.ntml_channel_id() {
        info!("Storing the #ntml posts of channel {channel}");
    }
    let mut shard = Shard::new(ShardId::ONE, token.clone(), intents);
    let http = Arc::new(HttpClient::new(token.clone()));
    let interaction_client = http.interaction(Id::new(bot_id));

    interaction_client
        .set_global_commands(&[
            commands::EventCommand::create_command().into(),
            commands::ResourcesCommand::create_command().into(),
        ])
        .await
        .expect("Could not register commands");

    debug!("Spawning background tasks");

    {
        let config = config.clone();
        let db = db.clone();
        let http = http.clone();
        tokio::spawn(async move {
            tasks::online::process(config, db, http).await;
        });
    };

    {
        let config = config.clone();
        let db = db.clone();
        let http = http.clone();
        tokio::spawn(async move {
            tasks::roles::process(config, db, http).await;
        });
    };

    {
        let config = config.clone();
        let db = db.clone();
        let http = http.clone();
        tokio::spawn(async move {
            tasks::off_roster::process(config, db, http).await;
        });
    };

    {
        let config = config.clone();
        let db = db.clone();
        let http = http.clone();
        tokio::spawn(async move {
            tasks::solo_certs::process(config, db, http).await;
        });
    };

    {
        let config = config.clone();
        let db = db.clone();
        let http = http.clone();
        tokio::spawn(async move {
            tasks::no_shows::process(config, db, http).await;
        });
    };

    {
        let config = config.clone();
        let db = db.clone();
        let http = http.clone();
        tokio::spawn(async move {
            tasks::streamers::process(config, db, http).await;
        });
    };

    info!("Connected to Gateway");
    let mut shutdown = std::pin::pin!(shutdown_signal());
    loop {
        let event = tokio::select! {
            event = shard.next_event() => event,
            () = &mut shutdown => {
                if let Err(e) = shard.close(CloseFrame::NORMAL).await {
                    warn!("Error closing the Gateway connection: {e}");
                }
                break;
            }
        };
        let event = match event {
            Ok(event) => event,
            Err(source) => {
                warn!("Error receiving event: {source:?}");
                if source.is_fatal() {
                    if let ReceiveMessageErrorType::FatallyClosed { close_code } = source.kind()
                        && let Some(hint) =
                            ntml::close_hint(*close_code, config.discord.ntml_channel_id())
                    {
                        error!("{hint}");
                    }
                    break;
                }
                continue;
            }
        };
        let http = http.clone();
        let config = config.clone();
        let db: Pool<Sqlite> = db.clone();
        tokio::spawn(async move {
            if let Err(e) = handle_event(event, http, bot_id, &config, &db).await {
                error!("Error in future: {e}");
            }
        });
    }
    vzdv::db::close(&db).await;
}

/// Handle all events send through the Gateway connection.
async fn handle_event(
    event: Event,
    http: Arc<HttpClient>,
    bot_id: u64,
    config: &Arc<Config>,
    db: &Pool<Sqlite>,
) -> Result<()> {
    commands::handler(&event, &http, bot_id, config, db).await?;
    events::handler(&event, &http, config, db).await?;

    Ok(())
}
