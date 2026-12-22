//! Log lines for changes to controllers' records: who was added, removed or changed,
//! when, by what, why, and what is different.
//!
//! [`RosterWatch`] reads what the DB holds about a controller before and after a change
//! and logs the difference, so a line says what happened and not what was meant to. It
//! never writes to the DB, and a failed read is logged instead of returned.
//!
//! The lines hold CIDs and roster facts only: no name, email address, Discord id, token,
//! or text that someone typed as a reason or a note.

use crate::{
    ControllerRating,
    sql::{self, Certification, Controller, SoloCert},
};
use itertools::Itertools;
use log::{debug, info, warn};
use sqlx::{Pool, Sqlite};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
};

/// Every line about a change starts with this, so the logs can be searched for it.
pub const PREFIX: &str = "Roster change:";

/// What a change did to a controller's place on the roster.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Not on the roster before, on it now.
    Added,
    /// On the roster before, not on it now.
    Removed,
    /// Something else about them is different.
    Changed,
    Unchanged,
    /// Their record could not be read before or after the change.
    Unknown,
}

/// Compares a controller's record before and after a change, and logs the difference.
pub struct RosterWatch {
    cid: u32,
    before: sqlx::Result<Option<RosterFacts>>,
}

impl RosterWatch {
    /// Read the controller's record. Call this before the change.
    pub async fn start(db: &Pool<Sqlite>, cid: u32) -> Self {
        Self {
            cid,
            before: RosterFacts::read(db, cid).await,
        }
    }

    /// Whether they were on the roster when last read.
    pub fn was_on_roster(&self) -> bool {
        matches!(&self.before, Ok(Some(facts)) if facts.on_roster)
    }

    /// Read the record again and log what is different, with what made the change and why
    /// in `cause`. Call this after the change; calling it again compares with this time.
    pub async fn log(&mut self, db: &Pool<Sqlite>, cause: &str) -> Kind {
        let after = RosterFacts::read(db, self.cid).await;
        let before = std::mem::replace(&mut self.before, after);
        match (&before, &self.before) {
            (Ok(before), Ok(after)) => {
                let (kind, line) = describe(self.cid, cause, before.as_ref(), after.as_ref());
                if kind == Kind::Unchanged {
                    debug!("{line}");
                } else {
                    info!("{line}");
                }
                kind
            }
            (Err(e), _) | (_, Err(e)) => {
                warn!(
                    "{}",
                    one_line(&format!(
                        "{PREFIX} {} by {cause}. What changed is not known, their record could \
                         not be read: {e}",
                        self.cid
                    ))
                );
                Kind::Unknown
            }
        }
    }
}

/// What the DB holds about a controller, as far as the log lines tell it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct RosterFacts {
    on_roster: bool,
    /// Empty when there is none.
    home_facility: String,
    rating: i8,
    roles: BTreeSet<String>,
    /// Empty when there are none.
    initials: String,
    loa_until: Option<String>,
    discord_linked: bool,
    /// Name and value by the row's id.
    certifications: BTreeMap<u32, (String, String)>,
    /// Position and expiration date by the row's id.
    solo_certs: BTreeMap<u32, (String, String)>,
}

impl RosterFacts {
    /// `None` when the DB has no record of the controller.
    async fn read(db: &Pool<Sqlite>, cid: u32) -> sqlx::Result<Option<Self>> {
        let controller: Option<Controller> = sqlx::query_as(sql::GET_CONTROLLER_BY_CID)
            .bind(cid)
            .fetch_optional(db)
            .await?;
        let Some(controller) = controller else {
            return Ok(None);
        };
        let certifications: Vec<Certification> = sqlx::query_as(sql::GET_ALL_CERTIFICATIONS_FOR)
            .bind(cid)
            .fetch_all(db)
            .await?;
        let solo_certs: Vec<SoloCert> = sqlx::query_as(sql::GET_ALL_SOLO_CERTS_FOR)
            .bind(cid)
            .fetch_all(db)
            .await?;
        Ok(Some(Self {
            on_roster: controller.is_on_roster,
            home_facility: controller.home_facility,
            rating: controller.rating,
            roles: controller
                .roles
                .split(',')
                .filter(|role| !role.is_empty())
                .map(str::to_owned)
                .collect(),
            initials: controller.operating_initials.unwrap_or_default(),
            loa_until: controller
                .loa_until
                .map(|date| date.format("%Y-%m-%d").to_string()),
            discord_linked: controller.discord_id.is_some(),
            certifications: certifications
                .into_iter()
                .map(|cert| (cert.id, (cert.name, cert.value)))
                .collect(),
            solo_certs: solo_certs
                .into_iter()
                .map(|solo| {
                    let until = solo.expiration_date.format("%Y-%m-%d").to_string();
                    (solo.id, (solo.position, until))
                })
                .collect(),
        }))
    }

    /// On or off the roster, and home or visitor.
    fn status(&self) -> String {
        match (self.on_roster, self.home_facility.as_str()) {
            (true, "ZDV") => "on the roster, home".to_owned(),
            (true, "") => "on the roster, visitor, home facility not recorded".to_owned(),
            (true, facility) => format!("on the roster, visitor from {facility}"),
            (false, "") => "off the roster".to_owned(),
            (false, facility) => format!("off the roster, home facility {facility}"),
        }
    }

    fn rating(&self) -> String {
        ControllerRating::try_from(self.rating)
            .map(|rating| rating.as_str().to_owned())
            .unwrap_or_else(|_| self.rating.to_string())
    }

    /// The roles, initials, certifications and solo certifications there are.
    fn held(&self) -> Vec<String> {
        let mut held = Vec::new();
        if !self.roles.is_empty() {
            held.push(format!("roles {}", self.roles.iter().join(",")));
        }
        if !self.initials.is_empty() {
            held.push(format!("initials {}", self.initials));
        }
        if !self.certifications.is_empty() {
            held.push(counted("certification", self.certifications.values()));
        }
        if !self.solo_certs.is_empty() {
            held.push(counted("solo certification", self.solo_certs.values()));
        }
        held
    }

    /// What is left of `self` that is not in `other`.
    fn without(&self, other: &Self) -> Self {
        let rows_without = |rows: &BTreeMap<u32, (String, String)>, others: &BTreeMap<u32, _>| {
            rows.iter()
                .filter(|(id, _)| !others.contains_key(id))
                .map(|(id, row)| (*id, row.clone()))
                .collect()
        };
        Self {
            roles: &self.roles - &other.roles,
            initials: if self.initials == other.initials {
                String::new()
            } else {
                self.initials.clone()
            },
            certifications: rows_without(&self.certifications, &other.certifications),
            solo_certs: rows_without(&self.solo_certs, &other.solo_certs),
            ..self.clone()
        }
    }
}

impl fmt::Display for RosterFacts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}, rating {}", self.status(), self.rating())?;
        if self.roles.is_empty() {
            write!(f, ", no roles")?;
        }
        if self.initials.is_empty() {
            write!(f, ", no initials")?;
        }
        if self.certifications.is_empty() {
            write!(f, ", 0 certifications")?;
        }
        for held in self.held() {
            write!(f, ", {held}")?;
        }
        Ok(())
    }
}

/// "2 certifications (GC T1 certified, LC T1 training)"
fn counted<'a>(what: &str, rows: impl ExactSizeIterator<Item = &'a (String, String)>) -> String {
    let count = rows.len();
    format!(
        "{count} {what}{} ({})",
        if count == 1 { "" } else { "s" },
        rows.map(|(name, value)| format!("{name} {value}"))
            .join(", ")
    )
}

/// `list` as a sentence's items, or "nothing".
fn or_nothing(list: Vec<String>) -> String {
    if list.is_empty() {
        "nothing".to_owned()
    } else {
        list.join(", ")
    }
}

fn or_none(value: &str) -> &str {
    if value.is_empty() { "none" } else { value }
}

/// Keep a line one line, whatever a form or VATUSA sent.
pub fn one_line(line: &str) -> String {
    line.replace(char::is_control, " ")
}

/// Every difference between two readings of a controller.
fn differences(before: &RosterFacts, after: &RosterFacts) -> Vec<String> {
    let mut list = Vec::new();
    if before.status() != after.status() {
        list.push(format!("{} -> {}", before.status(), after.status()));
    }
    if before.rating != after.rating {
        list.push(format!("rating {} -> {}", before.rating(), after.rating()));
    }
    let added = &after.roles - &before.roles;
    if !added.is_empty() {
        list.push(format!("roles added {}", added.iter().join(",")));
    }
    let removed = &before.roles - &after.roles;
    if !removed.is_empty() {
        list.push(format!("roles removed {}", removed.iter().join(",")));
    }
    if before.initials != after.initials {
        list.push(format!(
            "initials {} -> {}",
            or_none(&before.initials),
            or_none(&after.initials)
        ));
    }
    if before.loa_until != after.loa_until {
        list.push(format!(
            "LOA until {} -> {}",
            before.loa_until.as_deref().unwrap_or("none"),
            after.loa_until.as_deref().unwrap_or("none")
        ));
    }
    if before.discord_linked != after.discord_linked {
        list.push(if after.discord_linked {
            "Discord account linked".to_owned()
        } else {
            "Discord account unlinked".to_owned()
        });
    }
    let (gone, new) = (before.without(after), after.without(before));
    for (what, before, after, gone, new) in [
        (
            "certification",
            &before.certifications,
            &after.certifications,
            &gone.certifications,
            &new.certifications,
        ),
        (
            "solo certification",
            &before.solo_certs,
            &after.solo_certs,
            &gone.solo_certs,
            &new.solo_certs,
        ),
    ] {
        for (id, (name, now)) in after {
            if let Some((_, was)) = before.get(id).filter(|(_, was)| was != now) {
                list.push(format!("{what} {name} {was} -> {now}"));
            }
        }
        if !new.is_empty() {
            list.push(format!("added {}", counted(what, new.values())));
        }
        if !gone.is_empty() {
            list.push(format!("removed {}", counted(what, gone.values())));
        }
    }
    list
}

/// The line about a change, and what the change was.
fn describe(
    cid: u32,
    cause: &str,
    before: Option<&RosterFacts>,
    after: Option<&RosterFacts>,
) -> (Kind, String) {
    let none = RosterFacts::default();
    let known = before.is_some();
    let (before, after) = (before.unwrap_or(&none), after.unwrap_or(&none));
    let (kind, what) = match (before.on_roster, after.on_roster) {
        (false, true) => {
            let before = if known {
                before.to_string()
            } else {
                "no record".to_owned()
            };
            (Kind::Added, format!("Before: {before}. Now: {after}."))
        }
        (true, false) => {
            let mut cleared = before.without(after).held();
            if before.home_facility != after.home_facility {
                cleared.push(format!("home facility {}", before.home_facility));
            }
            let what = format!(
                "Before: {before}. Cleared: {}. Kept: {}.",
                or_nothing(cleared),
                or_nothing(after.held())
            );
            (Kind::Removed, what)
        }
        _ => {
            let list = differences(before, after);
            if list.is_empty() {
                (Kind::Unchanged, "Nothing is different.".to_owned())
            } else {
                (Kind::Changed, format!("{}.", list.join("; ")))
            }
        }
    };
    let did = match kind {
        Kind::Added => "added",
        Kind::Removed => "removed",
        Kind::Changed => "changed",
        Kind::Unchanged | Kind::Unknown => "not changed",
    };
    (
        kind,
        one_line(&format!("{PREFIX} {cid} {did} by {cause}. {what}")),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(rows: &[(u32, &str, &str)]) -> BTreeMap<u32, (String, String)> {
        rows.iter()
            .map(|(id, name, value)| (*id, (name.to_string(), value.to_string())))
            .collect()
    }

    fn home_controller() -> RosterFacts {
        RosterFacts {
            on_roster: true,
            home_facility: "ZDV".to_owned(),
            rating: 4,
            roles: ["WM", "MTR"].map(str::to_owned).into(),
            initials: "AB".to_owned(),
            certifications: rows(&[(1, "GC T1", "certified"), (2, "LC T1", "training")]),
            ..Default::default()
        }
    }

    #[test]
    fn a_removal_says_what_they_had_and_what_was_cleared_and_kept() {
        let before = home_controller();
        // what production's removal leaves today: the roles and certifications
        let mut after = RosterFacts {
            on_roster: false,
            home_facility: String::new(),
            initials: String::new(),
            ..before.clone()
        };
        assert_eq!(
            describe(7, "the test: a reason", Some(&before), Some(&after)),
            (
                Kind::Removed,
                "Roster change: 7 removed by the test: a reason. Before: on the roster, home, \
                 rating S3, roles MTR,WM, initials AB, 2 certifications (GC T1 certified, LC T1 \
                 training). Cleared: initials AB, home facility ZDV. Kept: roles MTR,WM, \
                 2 certifications (GC T1 certified, LC T1 training)."
                    .to_owned()
            )
        );

        // a removal that also clears the roles and certifications says that instead
        after.roles.clear();
        after.certifications.clear();
        let (_, line) = describe(7, "the test", Some(&before), Some(&after));
        assert!(
            line.ends_with(
                "Cleared: roles MTR,WM, initials AB, 2 certifications (GC T1 certified, LC T1 \
                 training), home facility ZDV. Kept: nothing."
            ),
            "{line}"
        );
    }

    #[test]
    fn an_addition_says_what_was_there_before() {
        let after = RosterFacts {
            home_facility: "ZAB".to_owned(),
            roles: BTreeSet::new(),
            certifications: BTreeMap::new(),
            ..home_controller()
        };
        let now = "Now: on the roster, visitor from ZAB, rating S3, no roles, 0 certifications, \
                   initials AB.";
        assert_eq!(
            describe(7, "the test", None, Some(&after)),
            (
                Kind::Added,
                format!("Roster change: 7 added by the test. Before: no record. {now}")
            )
        );
        let before = RosterFacts {
            rating: 3,
            certifications: rows(&[(1, "GC T1", "certified")]),
            ..Default::default()
        };
        assert_eq!(
            describe(7, "the test", Some(&before), Some(&after)).1,
            format!(
                "Roster change: 7 added by the test. Before: off the roster, rating S2, no roles, \
                 no initials, 1 certification (GC T1 certified). {now}"
            )
        );
    }

    #[test]
    fn a_change_lists_every_difference() {
        let before = home_controller();
        let after = RosterFacts {
            home_facility: "ZAB".to_owned(),
            rating: 5,
            roles: ["WM", "INS"].map(str::to_owned).into(),
            initials: "CD".to_owned(),
            loa_until: Some("2027-01-31".to_owned()),
            discord_linked: true,
            certifications: rows(&[(2, "LC T1", "certified"), (3, "APP T1", "training")]),
            solo_certs: rows(&[(1, "DEN_TWR", "2027-02-01")]),
            ..before.clone()
        };
        assert_eq!(
            describe(7, "the test", Some(&before), Some(&after)),
            (
                Kind::Changed,
                "Roster change: 7 changed by the test. on the roster, home -> on the roster, \
                 visitor from ZAB; rating S3 -> C1; roles added INS; roles removed MTR; initials \
                 AB -> CD; LOA until none -> 2027-01-31; Discord account linked; certification \
                 LC T1 training -> certified; added 1 certification (APP T1 training); removed \
                 1 certification (GC T1 certified); added 1 solo certification (DEN_TWR \
                 2027-02-01)."
                    .to_owned()
            )
        );
        assert_eq!(
            describe(7, "the test", Some(&before), Some(&before)).0,
            Kind::Unchanged
        );
        assert_eq!(describe(7, "the test", None, None).0, Kind::Unchanged);
    }

    #[test]
    fn a_line_stays_one_line() {
        let before = home_controller();
        let after = RosterFacts {
            initials: "A\nROSTER".to_owned(),
            ..before.clone()
        };
        let (_, line) = describe(7, "the test", Some(&before), Some(&after));
        assert!(line.ends_with("initials AB -> A ROSTER."), "{line}");
    }
}
