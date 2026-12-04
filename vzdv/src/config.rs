use crate::sql::Resource;
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use std::{fs, path::Path};

/// Default place to look for the config file.
pub const DEFAULT_CONFIG_FILE_NAME: &str = "vzdv.toml";

/// App configuration.
#[derive(Debug, Clone, Deserialize, Default)]
pub struct Config {
    pub hosted_domain: String,
    pub database: ConfigDatabase,
    pub staff: ConfigStaff,
    pub vatsim: ConfigVatsim,
    pub training: ConfigTraining,
    pub airports: ConfigAirports,
    pub weather: ConfigWeather,
    pub stats: ConfigStats,
    pub discord: ConfigDiscord,
    pub email: ConfigEmail,
    pub airspace_maps: ConfigAirspaceMaps,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ConfigDatabase {
    pub file: String,
    pub resource_category_ordering: Vec<String>,
    /// Resource categories that controllers don't need to read and initial.
    #[serde(default = "default_resource_categories_without_initials")]
    pub resource_categories_without_initials: Vec<String>,
}

fn default_resource_categories_without_initials() -> Vec<String> {
    vec!["Misc".to_string()]
}

impl ConfigDatabase {
    /// Whether roster controllers need to initial resources in this category: it's
    /// listed on the Resources page and isn't exempt.
    pub fn category_needs_initials(&self, category: &str) -> bool {
        self.resource_category_ordering
            .iter()
            .any(|c| c == category)
            && !self
                .resource_categories_without_initials
                .iter()
                .any(|c| c == category)
    }

    /// Whether roster controllers need to initial this resource: its category needs
    /// initials, and staff haven't marked it as not needing them.
    pub fn resource_needs_initials(&self, resource: &Resource) -> bool {
        !resource.initials_not_needed && self.category_needs_initials(&resource.category)
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ConfigStaff {
    pub email_domain: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ConfigVatsim {
    pub oauth_url_base: String,
    pub oauth_client_id: String,
    pub oauth_client_secret: String,
    pub oauth_client_callback_url: String,
    pub vatusa_api_key: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ConfigTraining {
    pub certifications: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ConfigAirports {
    pub all: Vec<Airport>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ConfigWeather {
    pub overview: Vec<String>,
    pub all: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct Airport {
    pub code: String,
    pub name: String,
    pub location: String,
    pub towered: bool,
    pub class: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ConfigStats {
    pub position_prefixes: Vec<String>,
    pub position_suffixes: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ConfigDiscord {
    pub join_link: String,
    pub bot_token: String,
    pub auth: ConfigDiscordAuth,
    pub guild_id: u64,
    pub online_channel: u64,
    pub online_message: Option<u64>,
    pub off_roster_channel: u64,
    pub webhooks: ConfigDiscordWebhooks,
    pub roles: ConfigDiscordRoles,
    pub owner_id: u64,
    pub solo_cert_expiration_channel: u64,
    pub streamers: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ConfigDiscordAuth {
    pub client_id: String,
    pub client_secret: String,
    pub redirect_uri: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ConfigDiscordWebhooks {
    pub staffing_request: String,
    pub new_feedback: String,
    pub feedback: String,
    pub new_visitor_app: String,
    pub errors: String,
    pub audit: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ConfigDiscordRoles {
    // status
    pub guest: u64,
    pub controller_otm: u64,
    pub home_controller: u64,
    pub visiting_controller: u64,
    pub event_controller: u64,

    // special
    pub vatusa_vatgov: u64,

    // staff
    pub sr_staff: u64,
    pub jr_staff: u64,

    // staff teams
    pub training_staff: u64,
    pub event_team: u64,
    pub fe_team: u64,
    pub web_team: u64,

    // ratings
    pub administrator: u64,
    pub supervisor: u64,
    pub instructor_3: u64,
    pub instructor_1: u64,
    pub controller_3: u64,
    pub controller_1: u64,
    pub student_3: u64,
    pub student_2: u64,
    pub student_1: u64,
    pub observer: u64,

    // certs
    pub t2_ctr: u64,
    pub t1_app: u64,
    pub t1_twr: u64,
    pub t1_gnd: u64,

    // misc
    pub ignore: u64,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ConfigEmail {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: String,
    pub from: String,
    pub reply_to: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ConfigAirspaceMaps {
    pub carto_key: String,
}

impl Config {
    /// Read the TOML file at the given path and load into the app's configuration file.
    pub fn load_from_disk(path: &Path) -> Result<Self> {
        if !Path::new(path).exists() {
            bail!("Config file \"{}\" not found", path.display());
        }
        let text = fs::read_to_string(path)?;
        let config: Config = toml::from_str(&text)?;
        Ok(config)
    }
}

#[cfg(test)]
mod tests {
    use super::ConfigDatabase;
    use crate::sql::Resource;

    #[test]
    fn test_category_needs_initials() {
        // older config files don't have the option; Misc is exempt by default
        let config: ConfigDatabase = toml::from_str(
            r#"
            file = "./vzdv_data.sqlite"
            resource_category_ordering = ["SOP", "LOA", "Misc"]
            "#,
        )
        .unwrap();
        assert!(config.category_needs_initials("SOP"));
        assert!(config.category_needs_initials("LOA"));
        assert!(!config.category_needs_initials("Misc"));
        // not listed on the Resources page
        assert!(!config.category_needs_initials("Other"));

        let config: ConfigDatabase = toml::from_str(
            r#"
            file = "./vzdv_data.sqlite"
            resource_category_ordering = ["SOP", "LOA", "Misc"]
            resource_categories_without_initials = ["LOA"]
            "#,
        )
        .unwrap();
        assert!(config.category_needs_initials("SOP"));
        assert!(!config.category_needs_initials("LOA"));
        assert!(config.category_needs_initials("Misc"));

        // staff can mark a single resource as not needing initials
        let mut resource = Resource {
            category: "SOP".to_string(),
            ..Default::default()
        };
        assert!(config.resource_needs_initials(&resource));
        resource.initials_not_needed = true;
        assert!(!config.resource_needs_initials(&resource));
        resource.initials_not_needed = false;
        resource.category = "LOA".to_string();
        assert!(!config.resource_needs_initials(&resource));
    }
}
