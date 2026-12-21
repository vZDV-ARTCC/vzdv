use anyhow::{Result, bail};
use chrono::TimeDelta;
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::Path,
};

use crate::ids::{AirportProcedure, arr_entry};

/// Default place to look for the config file.
pub const DEFAULT_CONFIG_FILE_NAME: &str = "vzdv.toml";
pub const DEFAULT_IDS_CONFIG_FILE_NAME: &str = "ids.json";
/// Default place to look for the runway data; see [`crate::runways`].
pub const DEFAULT_RUNWAYS_FILE_NAME: &str = "runways.json";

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
    #[serde(default)]
    pub ids: ConfigIdsOptions,
    #[serde(default)]
    pub dev_login: ConfigDevLogin,
}

/// Signing in without VATSIM, for local development.
///
/// Only a site built with the `dev-login` feature reads this; other builds warn
/// at start that it's set and ignore it.
#[derive(Debug, Clone, Deserialize, Default)]
pub struct ConfigDevLogin {
    /// Never in production: anyone who can reach the site can sign in as any controller.
    #[serde(default)]
    pub enabled: bool,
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
    /// The VATSIM status file that lists the data feed; only for tests and demos.
    #[serde(default)]
    pub status_url: Option<String>,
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
    /// The channel that follows vATCSCC's #ntml (the national traffic
    /// management log), read for the IDS. 0 or absent turns it off.
    #[serde(default)]
    pub ntml_channel: u64,
}

impl ConfigDiscord {
    /// The #ntml channel, if one is set.
    pub fn ntml_channel_id(&self) -> Option<u64> {
        (self.ntml_channel != 0).then_some(self.ntml_channel)
    }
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

/// Site-side IDS options from the main config file. The airport procedures
/// themselves live in the IDS config file; see [`ConfigIDS`].
#[derive(Debug, Clone, Deserialize)]
pub struct ConfigIdsOptions {
    #[serde(default)]
    pub vatis_jwt: VatisJwtMode,
    /// How many minutes an airport without an IDS procedure stays on the IDS
    /// list after the last flight plan or prefile to or from it.
    #[serde(default = "default_traffic_linger_minutes")]
    pub traffic_linger_minutes: u32,
    /// How far outside ZDV, in nautical miles, a SIGMET's or CWA's area may
    /// lie and still be listed on the IDS.
    #[serde(default = "default_weather_warnings_within_nm")]
    pub weather_warnings_within_nm: u32,
}

/// Default for [`ConfigIdsOptions::traffic_linger_minutes`].
pub const DEFAULT_TRAFFIC_LINGER_MINUTES: u32 = 30;

fn default_traffic_linger_minutes() -> u32 {
    DEFAULT_TRAFFIC_LINGER_MINUTES
}

/// Default for [`ConfigIdsOptions::weather_warnings_within_nm`].
pub const DEFAULT_WEATHER_WARNINGS_WITHIN_NM: u32 = 20;

fn default_weather_warnings_within_nm() -> u32 {
    DEFAULT_WEATHER_WARNINGS_WITHIN_NM
}

impl Default for ConfigIdsOptions {
    fn default() -> Self {
        Self {
            vatis_jwt: VatisJwtMode::default(),
            traffic_linger_minutes: DEFAULT_TRAFFIC_LINGER_MINUTES,
            weather_warnings_within_nm: DEFAULT_WEATHER_WARNINGS_WITHIN_NM,
        }
    }
}

impl ConfigIdsOptions {
    /// [`Self::traffic_linger_minutes`] as a duration.
    pub fn traffic_linger(&self) -> TimeDelta {
        TimeDelta::minutes(i64::from(self.traffic_linger_minutes))
    }
}

/// How strictly to check the JWT that vATIS attaches to IDS updates.
///
/// `enforce` unless the config file says otherwise. `log` and `off` accept
/// updates that carry no valid token, so they are for local development and
/// testing, not for a site on the internet.
#[derive(Debug, Clone, Copy, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum VatisJwtMode {
    /// Don't check tokens: accept every update.
    Off,
    /// Check tokens and log failures, but still accept the update.
    Log,
    /// Reject updates without a valid token (the default).
    #[default]
    Enforce,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ConfigIDS(pub HashMap<String, AirportProcedure>);

impl ConfigIDS {
    /// Read the JSON file at the given path and load into the app's configuration file.
    pub fn load_from_disk(path: &Path) -> Result<Self> {
        if !Path::new(path).exists() {
            bail!("Config file \"{}\" not found", path.display());
        }
        let text = fs::read_to_string(path)?;
        let config: ConfigIDS = serde_json::from_str(&text)?;
        Ok(config)
    }

    pub fn validate(&self) -> Result<()> {
        for (icao, entry) in self.0.iter() {
            match entry {
                AirportProcedure::Combined(proc) => {
                    // Check that all flow keys match their name field
                    if let Some((bad_flow_name, bad_flow)) =
                        proc.flows.iter().find(|f| *f.0 != f.1.name)
                    {
                        bail!(
                            "{bad_flow_name} flow name ({}) does not match for {icao}",
                            bad_flow.name
                        )
                    }
                    // Check that every rule mentions a flow present in `flows`
                    if let Some(bad_rule) = proc
                        .rules
                        .iter()
                        .find(|r| !proc.flows.contains_key(&r.use_flow))
                    {
                        bail!(
                            "Rule in {icao} references a flow that is not present in flows field! Rule: {bad_rule:?}"
                        )
                    }
                    if let Some(try_match) = &proc.try_match {
                        let Some(reference) = self.0.get(&try_match.icao) else {
                            bail!(
                                "tryMatch in {icao} references airport {} that is not configured",
                                try_match.icao
                            )
                        };
                        if matches!(
                            reference,
                            AirportProcedure::Combined(reference) if reference.try_match.is_some()
                        ) {
                            bail!(
                                "tryMatch in {icao} references {}, which also has tryMatch configured",
                                try_match.icao
                            )
                        }
                        for (reference_flow, flows) in &try_match.match_flows {
                            let reference_has_flow = match reference {
                                AirportProcedure::Combined(reference) => {
                                    reference.flows.contains_key(reference_flow)
                                }
                                AirportProcedure::Split(reference) => {
                                    reference.dep_flows.contains_key(reference_flow)
                                }
                            };
                            if !reference_has_flow {
                                bail!(
                                    "tryMatch in {icao} maps {}'s flow '{reference_flow}', which {} does not have",
                                    try_match.icao,
                                    try_match.icao
                                )
                            }
                            for flow in [&flows.vmc, &flows.imc] {
                                let Some(local) = proc.flows.get(flow) else {
                                    bail!(
                                        "tryMatch in {icao} maps {reference_flow} to local flow '{flow}' that is not configured"
                                    )
                                };
                                if let Some(limit) = &try_match.match_when_tailwind
                                    && let Some(rwy) = local
                                        .arr_rwys
                                        .iter()
                                        .find(|rwy| !limit.rwy_headings.contains_key(*rwy))
                                {
                                    bail!(
                                        "matchWhenTailwind in {icao} has no heading for runway {rwy} of flow '{flow}'"
                                    )
                                }
                            }
                        }
                        if let Some(limit) = &try_match.match_when_tailwind
                            && let Some((rwy, heading)) = limit
                                .rwy_headings
                                .iter()
                                .find(|(_, heading)| **heading > 360)
                        {
                            bail!(
                                "matchWhenTailwind in {icao} has a heading over 360 for runway {rwy}: {heading}"
                            )
                        }
                    }
                }
                AirportProcedure::Split(proc) => {
                    // Check that only arrival flows have variants, that a flow with
                    // variants has no runways of its own, and that each variant is an
                    // arrival flow without variants
                    if let Some(flow_name) = proc
                        .dep_flows
                        .iter()
                        .find_map(|(name, flow)| (!flow.variants.is_empty()).then_some(name))
                    {
                        bail!(
                            "Dep flow '{flow_name}' in {icao} has variants; only arrival flows can"
                        )
                    }
                    for (flow_name, flow) in &proc.arr_flows {
                        if !flow.variants.is_empty() && !flow.rwys.is_empty() {
                            bail!("Arr flow '{flow_name}' in {icao} has both runways and variants")
                        }
                        for variant in &flow.variants {
                            match proc.arr_flows.get(&variant.flow) {
                                None => bail!(
                                    "Arr flow '{flow_name}' in {icao} has variant '{}' not present in arrFlows",
                                    variant.flow
                                ),
                                Some(shown) if !shown.variants.is_empty() => bail!(
                                    "Arr flow '{flow_name}' in {icao} has variant '{}', which has variants itself",
                                    variant.flow
                                ),
                                Some(_) => {}
                            }
                        }
                    }
                    // Check that every departure flow only uses defined corridors
                    for (flow_name, flow) in &proc.dep_flows {
                        if let Some(corridor) = flow
                            .rwys
                            .values()
                            .flatten()
                            .find(|corridor| !proc.dep_corridors.contains_key(*corridor))
                        {
                            bail!(
                                "Dep flow '{flow_name}' in {icao} uses corridor '{corridor}' not present in depCorridors"
                            )
                        }
                    }
                    // Check that each STAR is in one gate and no STAR has a gate's name
                    let mut star_gates = HashMap::new();
                    for (gate, info) in &proc.arr_gates {
                        for star in &info.stars {
                            if proc.arr_gates.contains_key(star) {
                                bail!(
                                    "STAR '{star}' of gate '{gate}' in {icao} has the name of a gate"
                                )
                            }
                            if let Some(other) = star_gates.insert(star, gate) {
                                bail!("STAR '{star}' in {icao} is in gates '{other}' and '{gate}'")
                            }
                        }
                    }
                    // Check that every arrival flow only names defined gates or their STARs,
                    // and lands no STAR on a runway twice
                    for (flow_name, flow) in &proc.arr_flows {
                        for (rwy, entries) in &flow.rwys {
                            let mut landing = HashSet::new();
                            for entry in entries {
                                let Some((_, stars)) = arr_entry(&proc.arr_gates, entry) else {
                                    bail!(
                                        "Arr flow '{flow_name}' in {icao} uses '{entry}', which is neither a gate in arrGates nor one of their STARs"
                                    )
                                };
                                if let Some(star) =
                                    stars.into_iter().find(|star| !landing.insert(*star))
                                {
                                    bail!(
                                        "Arr flow '{flow_name}' in {icao} lands STAR '{star}' on runway {rwy} twice"
                                    )
                                }
                            }
                        }
                    }
                    // Check that every rule references valid dep and arr flows
                    for rule in &proc.rules {
                        if !proc.dep_flows.contains_key(&rule.use_dep_flow) {
                            bail!(
                                "Rule in {icao} references dep flow '{}' not present in depFlows! Rule: {rule:?}",
                                rule.use_dep_flow
                            )
                        }
                        if !proc.arr_flows.contains_key(&rule.use_arr_flow) {
                            bail!(
                                "Rule in {icao} references arr flow '{}' not present in arrFlows! Rule: {rule:?}",
                                rule.use_arr_flow
                            )
                        }
                    }
                }
            }
            for (direction_bounds, speed_bounds) in entry.rule_bounds() {
                if let Some(bounds) = direction_bounds
                    && (bounds.wind_from > 360 || bounds.wind_to > 360)
                {
                    bail!("Rule in {icao} has a wind direction over 360: {bounds:?}")
                }
                if let Some(bounds) = speed_bounds
                    && bounds.min_kts > bounds.max_kts
                {
                    bail!("Rule in {icao} has minKts above maxKts: {bounds:?}")
                }
            }
        }

        Ok(())
    }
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
    use super::{
        Config, ConfigDatabase, ConfigDevLogin, ConfigDiscord, ConfigIDS, ConfigIdsOptions,
        DEFAULT_WEATHER_WARNINGS_WITHIN_NM, VatisJwtMode,
    };
    use crate::ids::{AirportProcedure, arr_entry, arrival_landings};
    use chrono::TimeDelta;
    use itertools::Itertools;
    use std::collections::{BTreeMap, BTreeSet};

    fn config(value: serde_json::Value) -> ConfigIDS {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn shipped_ids_config_is_valid() {
        let text = std::fs::read_to_string("../ids.json").unwrap();
        let config: ConfigIDS = serde_json::from_str(&text).unwrap();
        config.validate().unwrap();
    }

    #[test]
    fn rejects_unknown_departure_corridor() {
        let config = config(serde_json::json!({
            "KDEN": {
                "type": "split",
                "depCorridors": { "N": { "direction": "NORTH", "gates": [] } },
                "depFlows": { "NORTH": { "rwys": { "34L": ["N", "E"] } } },
                "arrFlows": {},
                "rules": []
            }
        }));
        let err = config.validate().unwrap_err().to_string();
        assert!(err.contains("corridor 'E'"), "{err}");
    }

    #[test]
    fn rejects_unknown_arrival_entries_and_repeated_stars() {
        let validate = |gates: &serde_json::Value, rwys: serde_json::Value| {
            config(serde_json::json!({
                "KDEN": {
                    "type": "split",
                    "depCorridors": {},
                    "depFlows": {},
                    "arrGates": gates,
                    "arrFlows": { "EAST": { "rwys": rwys } },
                    "rules": []
                }
            }))
            .validate()
        };
        let err = |gates: &serde_json::Value, rwys: serde_json::Value| {
            validate(gates, rwys).unwrap_err().to_string()
        };
        let gates = serde_json::json!({
            "NE": { "stars": ["AALLE", "LAWGR"] },
            "SE": { "stars": ["CLASH", "NIIXX"] }
        });
        // whole gates, single STARs, and a gate's STARs split over runways
        assert!(validate(&gates, serde_json::json!({ "7": ["SE"], "8": ["NE"] })).is_ok());
        let split = serde_json::json!({ "7": ["CLASH", "NE"], "8": ["NIIXX", "LAWGR"] });
        assert!(validate(&gates, split).is_ok());
        let message = err(&gates, serde_json::json!({ "7": ["SW"], "8": ["NE"] }));
        assert!(message.contains("uses 'SW', which is neither"), "{message}");
        let message = err(&gates, serde_json::json!({ "7": ["SE", "NIIXX"] }));
        assert!(
            message.contains("STAR 'NIIXX' on runway 7 twice"),
            "{message}"
        );
        let message = err(&gates, serde_json::json!({ "7": ["NE", "NE"] }));
        assert!(
            message.contains("STAR 'AALLE' on runway 7 twice"),
            "{message}"
        );
        let shared = serde_json::json!({
            "NE": { "stars": ["AALLE"] },
            "SE": { "stars": ["AALLE"] }
        });
        let message = err(&shared, serde_json::json!({}));
        assert!(
            message.contains("STAR 'AALLE' in KDEN is in gates"),
            "{message}"
        );
        let named = serde_json::json!({ "NE": { "stars": ["SE"] }, "SE": { "stars": [] } });
        let message = err(&named, serde_json::json!({}));
        assert!(message.contains("has the name of a gate"), "{message}");
    }

    /// KDEN's arrival gates: each gate's RNAV and non-RNAV STARs (grouped as in the
    /// ZDV-D01 LOA), and the runway each RNAV STAR lands on in ten arrival flows. The
    /// owner gave four flows on 2026-12-16 (vzdv-work#17); the other six follow the
    /// Runway Assignment Chart of the ZDV cheat sheet, as the owner asked. A gate's
    /// non-RNAV STARs land on every runway of its RNAV STARs. The four converging
    /// flows are shown as their variants, whose gates land as the owner's gate lines
    /// of 2026-12-17 and 2026-12-18 say, every STAR of a gate on all of its runways.
    #[test]
    fn shipped_kden_arrival_gates_are_the_owners_and_the_cheat_sheets() {
        let text = std::fs::read_to_string("../ids.json").unwrap();
        let config: ConfigIDS = serde_json::from_str(&text).unwrap();
        let AirportProcedure::Split(kden) = &config.0["KDEN"] else {
            panic!("KDEN is a split airport");
        };
        let stars: BTreeMap<_, _> = kden
            .arr_gates
            .iter()
            .map(|(gate, info)| (gate.as_str(), info.stars.join(" ")))
            .collect();
        assert_eq!(
            stars,
            BTreeMap::from([
                ("NE", "AALLE LAWGR LANDR".to_string()),
                ("NW", "FLATI LONGZ RAMMS TOMSN".to_string()),
                ("SE", "CLASH NIIXX DANDD QUAIL".to_string()),
                ("SW", "SSKII TBARR LARKS POWDR".to_string()),
            ])
        );
        // in the chart's order
        let rnav = [
            "AALLE", "LAWGR", "CLASH", "NIIXX", "TBARR", "SSKII", "LONGZ", "FLATI",
        ];
        let gazelle = ["35R", "35R", "35R", "35R", "35R", "35L", "34R", "34R"];
        let greyhound = ["17R", "17R", "17R", "17R", "16R", "16R", "16L", "17R"];
        let given = [
            ("EAST ALL", ["8", "8", "7", "7", "7", "7", "8", "8"]),
            ("WEST ALL", ["26", "26", "25", "25", "25", "25", "26", "26"]),
            (
                "HONEY BADGER (ARR)",
                ["16L", "16L", "35R", "35R", "35L", "35L", "16R", "16R"],
            ),
            (
                "HONEY BADGER (DEP)",
                ["26", "26", "26", "26", "7", "7", "7", "7"],
            ),
            // the cheat sheet: Gazelle, Sea Cucumber, Greyhound and Spider Pig
            ("NORTH CALM", gazelle),
            ("NORTH ALL (VMC)", gazelle),
            (
                "NORTH IMC",
                ["35R", "35R", "35R", "35L", "35L", "35R", "34R", "34R"],
            ),
            ("SOUTH CALM", greyhound),
            ("SOUTH ALL (VMC)", greyhound),
            (
                "SOUTH IMC",
                ["17R", "17L", "17L", "17L", "16R", "16R", "16R", "17R"],
            ),
        ];
        // gate → its runways; North East's east half keeps the owner's runways in
        // 7/35L/35R, and its NW gate (34R only) takes 35L (vzdv-work#17, Q1)
        let gate_lines = [
            (
                "NORTH EAST (MORE NORTH)",
                "NE 35R; NW 34R; SE 35L 35R; SW 34R 35L",
            ),
            ("NORTH EAST (MORE EAST)", "NE 35R; NW 35L; SE 35L 35R; SW 7"),
            (
                "NORTH WEST (MORE NORTH)",
                "NE 35R; NW 34R; SE 35L 35R; SW 34R 35L",
            ),
            (
                "NORTH WEST (MORE WEST)",
                "NE 35R; NW 34R; SE 26 35L 35R; SW 34R 35L",
            ),
            (
                "SOUTH EAST VISUAL (MORE SOUTH)",
                "NE 16L 17R; NW 16L 16R; SE 17R; SW 16R",
            ),
            (
                "SOUTH EAST VISUAL (MORE EAST)",
                "NE 16L 17R; NW 16L 16R 7; SE 17R; SW 16R",
            ),
            (
                "SOUTH EAST INSTRUMENT (MORE SOUTH)",
                "NE 17R; NW 16R; SE 17R; SW 16R",
            ),
            (
                "SOUTH EAST INSTRUMENT (MORE EAST)",
                "NE 17R; NW 16R 7; SE 17R; SW 16R",
            ),
            ("SOUTH WEST (MORE SOUTH)", "NE 16L; NW 16R; SE 16L; SW 16R"),
            (
                "SOUTH WEST (MORE WEST)",
                "NE 16L; NW 16R; SE 16L 26; SW 16R",
            ),
        ];
        assert_eq!(kden.arr_flows.len(), 24);
        let mut bands = Vec::new();
        for (name, flow) in kden.arr_flows.iter().sorted_by_key(|(name, _)| *name) {
            if !flow.variants.is_empty() {
                let variants = flow.variants.iter().map(|v| v.flow.as_str()).collect_vec();
                bands.push((name.as_str(), variants));
                continue;
            }
            // STAR → the runways it lands on
            let mut landing: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
            for (rwy, entries) in &flow.rwys {
                for entry in entries {
                    for star in arr_entry(&kden.arr_gates, entry).unwrap().1 {
                        landing.entry(star).or_default().push(rwy);
                    }
                }
            }
            landing.values_mut().for_each(|rwys| rwys.sort());
            if let Some((_, lines)) = gate_lines.iter().find(|(line_name, _)| line_name == name) {
                for line in lines.split("; ") {
                    let (gate, rwys) = line.split_once(' ').unwrap();
                    let rwys = rwys.split(' ').sorted().collect_vec();
                    for star in &kden.arr_gates[gate].stars {
                        assert_eq!(landing[star.as_str()], rwys, "{name}: {gate} {star}");
                    }
                }
                continue;
            }
            let Some((_, rwys)) = given.iter().find(|(given_name, _)| given_name == name) else {
                panic!("{name} is neither given, nor from the chart, nor a converging variant");
            };
            for (star, rwy) in rnav.iter().zip(rwys) {
                assert_eq!(landing[star], [*rwy], "{name}: {star}");
            }
            for info in kden.arr_gates.values() {
                let gate_rwys: Vec<_> = info
                    .stars
                    .iter()
                    .filter(|star| rnav.contains(&star.as_str()))
                    .flat_map(|star| landing[star.as_str()].iter().copied())
                    .sorted()
                    .dedup()
                    .collect();
                for star in info
                    .stars
                    .iter()
                    .filter(|star| !rnav.contains(&star.as_str()))
                {
                    assert_eq!(landing[star.as_str()], gate_rwys, "{name}: {star}");
                }
            }
        }
        assert_eq!(
            bands,
            [
                (
                    "NORTH EAST",
                    vec!["NORTH EAST (MORE NORTH)", "NORTH EAST (MORE EAST)"]
                ),
                (
                    "NORTH WEST",
                    vec!["NORTH WEST (MORE NORTH)", "NORTH WEST (MORE WEST)"]
                ),
                (
                    "SOUTH EAST",
                    vec![
                        "SOUTH EAST VISUAL (MORE SOUTH)",
                        "SOUTH EAST VISUAL (MORE EAST)",
                        "SOUTH EAST INSTRUMENT (MORE SOUTH)",
                        "SOUTH EAST INSTRUMENT (MORE EAST)"
                    ]
                ),
                (
                    "SOUTH WEST",
                    vec!["SOUTH WEST (MORE SOUTH)", "SOUTH WEST (MORE WEST)"]
                ),
            ]
        );
    }

    /// Every KDEN arrival flow the page can show, and every flow a wind rule picks
    /// (or its variants), has gates on each of its runways and lands them on no
    /// other runway, so no KDEN flow hides the arrival-gate table.
    #[test]
    fn every_kden_arrival_flow_and_rule_has_gates() {
        let text = std::fs::read_to_string("../ids.json").unwrap();
        let config: ConfigIDS = serde_json::from_str(&text).unwrap();
        let AirportProcedure::Split(kden) = &config.0["KDEN"] else {
            panic!("KDEN is a split airport");
        };
        // the flows a name is shown as: itself, or its variants
        let shown = |name: &str| {
            let flow = kden
                .arr_flows
                .get(name)
                .unwrap_or_else(|| panic!("{name} is not in arrFlows"));
            if flow.variants.is_empty() {
                vec![name.to_string()]
            } else {
                flow.variants.iter().map(|v| v.flow.clone()).collect()
            }
        };
        let check = |name: &str| {
            let flow = &kden.arr_flows[name];
            let rwys: BTreeSet<String> = flow.rwys.keys().cloned().collect();
            let landed: BTreeSet<String> = arrival_landings(&flow.rwys, &kden.arr_gates)
                .into_iter()
                .map(|landing| landing.rwy)
                .collect();
            assert!(!rwys.is_empty(), "{name} has no runways");
            assert_eq!(landed, rwys, "{name}: the runways its gates land on");
        };
        for name in kden.arr_flows.keys() {
            shown(name).iter().for_each(|name| check(name));
        }
        for rule in &kden.rules {
            shown(&rule.use_arr_flow)
                .iter()
                .for_each(|name| check(name));
        }
    }

    #[test]
    fn rejects_variants_outside_arrival_flows_unknown_or_nested() {
        let validate = |dep_flows: serde_json::Value, arr_flows: serde_json::Value| {
            config(serde_json::json!({
                "KDEN": {
                    "type": "split",
                    "depCorridors": {},
                    "depFlows": dep_flows,
                    "arrFlows": arr_flows,
                    "rules": []
                }
            }))
            .validate()
        };
        let band = |flow: &str| {
            serde_json::json!({ "variants": [{
                "directionBounds": { "windFrom": 350, "clockDir": "cw", "windTo": 44 },
                "flow": flow
            }] })
        };
        let half = serde_json::json!({ "rwys": { "7": [] } });
        let err = |dep_flows: serde_json::Value, arr_flows: serde_json::Value| {
            validate(dep_flows, arr_flows).unwrap_err().to_string()
        };
        assert!(
            validate(
                serde_json::json!({}),
                serde_json::json!({ "BAND": band("HALF"), "HALF": half })
            )
            .is_ok()
        );
        let message = err(
            serde_json::json!({ "BAND": band("HALF") }),
            serde_json::json!({ "HALF": half }),
        );
        assert!(message.contains("only arrival flows can"), "{message}");
        let both = serde_json::json!({ "rwys": { "7": [] }, "variants": band("HALF")["variants"] });
        let message = err(
            serde_json::json!({}),
            serde_json::json!({ "BAND": both, "HALF": half }),
        );
        assert!(message.contains("both runways and variants"), "{message}");
        let message = err(
            serde_json::json!({}),
            serde_json::json!({ "BAND": band("GONE") }),
        );
        assert!(message.contains("variant 'GONE' not present"), "{message}");
        let message = err(
            serde_json::json!({}),
            serde_json::json!({ "BAND": band("MID"), "MID": band("HALF"), "HALF": half }),
        );
        assert!(message.contains("which has variants itself"), "{message}");
    }

    #[test]
    fn rejects_try_match_of_missing_reference_flow() {
        let config = config(serde_json::json!({
            "KDEN": {
                "type": "split",
                "depCorridors": {},
                "depFlows": { "NORTH": { "rwys": {} } },
                "arrFlows": {},
                "rules": []
            },
            "KAPA": {
                "type": "combined",
                "flows": { "N": { "name": "N", "depRwys": [], "arrRwys": [] } },
                "rules": [],
                "tryMatch": {
                    "icao": "KDEN",
                    "matchFlows": { "SOUTH": { "vmc": "N", "imc": "N" } }
                }
            }
        }));
        let err = config.validate().unwrap_err().to_string();
        assert!(err.contains("'SOUTH'"), "{err}");
    }

    /// A `tryMatch` with `matchWhenTailwind`: KDEN's NORTH maps to KCFO's N
    /// (runway 35, `heading`), and its SOUTH to S (runway 17, `heading_17`).
    fn tailwind_config(heading: u16, heading_17: Option<u16>) -> ConfigIDS {
        let mut headings = serde_json::json!({ "35": heading });
        if let Some(heading_17) = heading_17 {
            headings["17"] = heading_17.into();
        }
        config(serde_json::json!({
            "KDEN": {
                "type": "split",
                "depCorridors": {},
                "depFlows": { "NORTH": { "rwys": {} }, "SOUTH": { "rwys": {} } },
                "arrFlows": {},
                "rules": []
            },
            "KCFO": {
                "type": "combined",
                "flows": {
                    "N": { "name": "N", "depRwys": ["35"], "arrRwys": ["35"] },
                    "S": { "name": "S", "depRwys": ["17"], "arrRwys": ["17"] }
                },
                "rules": [],
                "tryMatch": {
                    "icao": "KDEN",
                    "matchFlows": {
                        "NORTH": { "vmc": "N", "imc": "N" },
                        "SOUTH": { "vmc": "S", "imc": "S" }
                    },
                    "matchWhenTailwind": { "maxKts": 9, "rwyHeadings": headings }
                }
            }
        }))
    }

    #[test]
    fn accepts_tailwind_limit_with_every_arrival_runway() {
        tailwind_config(360, Some(180)).validate().unwrap();
    }

    #[test]
    fn rejects_tailwind_limit_without_a_runway_heading() {
        let err = tailwind_config(360, None)
            .validate()
            .unwrap_err()
            .to_string();
        assert!(err.contains("runway 17"), "{err}");
    }

    #[test]
    fn rejects_tailwind_limit_heading_over_360() {
        let err = tailwind_config(361, Some(180))
            .validate()
            .unwrap_err()
            .to_string();
        assert!(err.contains("over 360"), "{err}");
    }

    #[test]
    fn rejects_inverted_speed_bounds() {
        let config = config(serde_json::json!({
            "KAPA": {
                "type": "combined",
                "flows": { "N": { "name": "N", "depRwys": [], "arrRwys": [] } },
                "rules": [{ "conds": ["VFR"], "useFlow": "N", "speedBounds": { "minKts": 10, "maxKts": 5 } }]
            }
        }));
        assert!(config.validate().is_err());
    }

    /// The `[discord]` table of a config file.
    fn discord_table(text: &str) -> ConfigDiscord {
        let table: toml::Table = toml::from_str(text).unwrap();
        table["discord"].clone().try_into().unwrap()
    }

    #[test]
    fn example_configs_have_ntml_off() {
        for file in ["../vzdv.example.toml", "../vzdv.empty.toml"] {
            let text = std::fs::read_to_string(file).unwrap();
            assert!(text.contains("\nntml_channel = 0\n"), "{file}");
            assert_eq!(discord_table(&text).ntml_channel_id(), None, "{file}");
        }
    }

    #[test]
    fn ntml_channel_is_optional() {
        let text = std::fs::read_to_string("../vzdv.empty.toml").unwrap();
        let without = discord_table(&text.replace("ntml_channel = 0\n", ""));
        assert_eq!(without.ntml_channel, 0);
        assert_eq!(without.ntml_channel_id(), None);
        let with = discord_table(&text.replace("ntml_channel = 0", "ntml_channel = 1234567890"));
        assert_eq!(with.ntml_channel_id(), Some(1234567890));
    }

    /// The `[ids]` table of a config file.
    fn ids_table(text: &str) -> ConfigIdsOptions {
        let table: toml::Table = toml::from_str(text).unwrap();
        table["ids"].clone().try_into().unwrap()
    }

    #[test]
    fn traffic_linger_is_30_minutes_unless_set() {
        for file in ["../vzdv.example.toml", "../vzdv.empty.toml"] {
            let text = std::fs::read_to_string(file).unwrap();
            assert!(text.contains("\ntraffic_linger_minutes = 30\n"), "{file}");
            assert_eq!(ids_table(&text).traffic_linger_minutes, 30, "{file}");
        }
        // config files from before the option still load
        let text = std::fs::read_to_string("../vzdv.empty.toml").unwrap();
        let without = ids_table(&text.replace("traffic_linger_minutes = 30\n", ""));
        assert_eq!(without.traffic_linger(), TimeDelta::minutes(30));
        let without: ConfigIdsOptions = toml::from_str("").unwrap();
        assert_eq!(without.traffic_linger_minutes, 30);
        assert_eq!(ConfigIdsOptions::default().traffic_linger_minutes, 30);
        let with =
            ids_table(&text.replace("traffic_linger_minutes = 30", "traffic_linger_minutes = 45"));
        assert_eq!(with.traffic_linger(), TimeDelta::minutes(45));
    }

    #[test]
    fn weather_warnings_within_nm_is_20_unless_set() {
        for file in ["../vzdv.example.toml", "../vzdv.empty.toml"] {
            let text = std::fs::read_to_string(file).unwrap();
            assert!(
                text.contains("\nweather_warnings_within_nm = 20\n"),
                "{file}"
            );
            assert_eq!(ids_table(&text).weather_warnings_within_nm, 20, "{file}");
        }
        // config files from before the option still load
        let text = std::fs::read_to_string("../vzdv.empty.toml").unwrap();
        let without = ids_table(&text.replace("weather_warnings_within_nm = 20\n", ""));
        assert_eq!(without.weather_warnings_within_nm, 20);
        let without: ConfigIdsOptions = toml::from_str("").unwrap();
        assert_eq!(without.weather_warnings_within_nm, 20);
        assert_eq!(ConfigIdsOptions::default().weather_warnings_within_nm, 20);
        assert_eq!(DEFAULT_WEATHER_WARNINGS_WITHIN_NM, 20);
        let with = ids_table(&text.replace(
            "weather_warnings_within_nm = 20",
            "weather_warnings_within_nm = 25",
        ));
        assert_eq!(with.weather_warnings_within_nm, 25);
    }

    #[test]
    fn vatis_jwt_is_enforce_unless_set() {
        let line = "vatis_jwt = \"enforce\"\n";
        for file in ["../vzdv.example.toml", "../vzdv.empty.toml"] {
            let text = std::fs::read_to_string(file).unwrap();
            assert!(text.contains(&format!("\n{line}")), "{file}");
            assert_eq!(ids_table(&text).vatis_jwt, VatisJwtMode::Enforce, "{file}");
        }
        assert_eq!(VatisJwtMode::default(), VatisJwtMode::Enforce);
        assert_eq!(ConfigIdsOptions::default().vatis_jwt, VatisJwtMode::Enforce);
        assert_eq!(Config::default().ids.vatis_jwt, VatisJwtMode::Enforce);

        // a config file without the key, or without the [ids] table, gets enforce
        let text = std::fs::read_to_string("../vzdv.example.toml").unwrap();
        let without = ids_table(&text.replace(line, ""));
        assert_eq!(without.vatis_jwt, VatisJwtMode::Enforce);
        let without: ConfigIdsOptions = toml::from_str("").unwrap();
        assert_eq!(without.vatis_jwt, VatisJwtMode::Enforce);
        let (before_ids, _) = text.split_once("\n[ids]\n").unwrap();
        let without: Config = toml::from_str(before_ids).unwrap();
        assert_eq!(without.ids.vatis_jwt, VatisJwtMode::Enforce);

        // log and off can still be chosen
        for (value, mode) in [
            ("off", VatisJwtMode::Off),
            ("log", VatisJwtMode::Log),
            ("enforce", VatisJwtMode::Enforce),
        ] {
            let with = ids_table(&text.replace(line, &format!("vatis_jwt = \"{value}\"\n")));
            assert_eq!(with.vatis_jwt, mode, "{value}");
        }
        // any other value is an error, not a quiet fallback to a weaker mode
        for value in ["Enforce", "LOG", "strict", ""] {
            let with = text.replace(line, &format!("vatis_jwt = \"{value}\"\n"));
            let error = toml::from_str::<Config>(&with).unwrap_err().to_string();
            assert!(error.contains("unknown variant"), "{value}: {error}");
        }
    }

    #[test]
    fn test_dev_login_is_off_unless_enabled() {
        // the section is optional, and an empty one is off
        let config: ConfigDevLogin = toml::from_str("").unwrap();
        assert!(!config.enabled);
        assert!(!ConfigDevLogin::default().enabled);

        let config: ConfigDevLogin = toml::from_str("enabled = true").unwrap();
        assert!(config.enabled);
    }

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
    }
}
