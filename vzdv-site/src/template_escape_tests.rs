//! Every template HTML-escapes the values it prints.
//!
//! Each test renders one template with `<script>` text in every field that comes from a
//! user, VATSIM, VATUSA, Discord, the database or another site, and checks that the page
//! holds that text escaped and never as a tag. HTML that is printed on purpose goes through
//! the `sanitize_html` filter; those tests check that formatting stays and script does not.

use minijinja::{Environment, Value, context};
use serde_json::json;
use std::{collections::BTreeMap, fs, path::Path};

const DATE: &str = "2026-12-19T08:00:00+00:00";

/// Text with a tag in it, named after the field that carries it.
fn x(field: &str) -> String {
    format!("<script>{field}</script>")
}

/// How `x(field)` reads once HTML-escaped.
fn escaped(field: &str) -> String {
    format!("&lt;script&gt;{field}&lt;&#x2f;script&gt;")
}

fn templates() -> Environment<'static> {
    let mut env = crate::load_templates().unwrap();
    env.set_loader(minijinja::path_loader(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/templates"
    )));
    env
}

fn render(name: &str, ctx: Value) -> String {
    templates()
        .get_template(name)
        .and_then(|template| template.render(ctx))
        .unwrap_or_else(|e| panic!("{name}: {e:#}"))
}

/// Check that every field is in the page escaped, and none of them as a tag.
fn assert_escaped(name: &str, html: &str, fields: &[&str]) {
    for field in fields {
        assert!(
            !html.contains(&x(field)),
            "{name}: `{field}` is printed as HTML"
        );
        assert!(
            html.contains(&escaped(field)),
            "{name}: `{field}` is not in the page escaped"
        );
    }
}

/// A signed-in admin with every staff flag, so every staff-only part of a page renders.
fn admin() -> serde_json::Value {
    json!({
        "cid": 1000001,
        "first_name": x("user_first_name"),
        "last_name": x("user_last_name"),
        "is_home": true,
        "on_roster": true,
        "is_some_staff": true,
        "is_named_staff": true,
        "is_training_staff": true,
        "is_event_staff": true,
        "is_admin": true,
    })
}

/// Pages that print nothing from outside the site: static text, config values, or
/// numbers and dates the server makes itself. Every other template has a test here.
const PRINT_NOTHING_FROM_OUTSIDE: &[&str] = &[
    "404.jinja",
    "admin/activity_report_container.jinja",
    "airspace/airports.jinja",
    "airspace/kden.jinja",
    "airspace/pilot_glance.jinja",
    "airspace/staffing_request.jinja",
    "auth/dev_login.jinja",
    "auth/login_complete.jinja",
    "changelog.jinja",
    "events/upcoming_events.jinja",
    "facility/roster_stats.jinja",
    "facility/visitor_application.jinja",
    "homepage/flights.jinja",
    "homepage/home.jinja",
    "privacy_policy.jinja",
    "terms_of_use.jinja",
];

/// Templates the tests below render.
const TESTED: &[&str] = &[
    "_error.jinja",
    "_layout.jinja",
    "admin/activity_report.jinja",
    "admin/audit_log.jinja",
    "admin/emails.jinja",
    "admin/feedback.jinja",
    "admin/logs.jinja",
    "admin/no_show_list.jinja",
    "admin/off_roster_list.jinja",
    "admin/resource_initials.jinja",
    "admin/resources.jinja",
    "admin/solo_cert_list.jinja",
    "admin/visitor_applications.jinja",
    "airspace/flights.jinja",
    "airspace/kden_data.jinja",
    "airspace/pilot_glance_data.jinja",
    "airspace/splits.jinja",
    "airspace/weather.jinja",
    "controller/controller.jinja",
    "controller/history.jinja",
    "controller/training_notes.jinja",
    "events/event.jinja",
    "events/upcoming_events_snippet.jinja",
    "facility/activity.jinja",
    "facility/aliasref.jinja",
    "facility/resources.jinja",
    "facility/roster.jinja",
    "facility/staff.jinja",
    "facility/visitor_application_form.jinja",
    "feedback.jinja",
    "homepage/cotm.jinja",
    "homepage/online_controllers.jinja",
    "homepage/weather.jinja",
    "user/discord.jinja",
    "user/training_notes.jinja",
];

/// A new template gets a test here, or a place in `PRINT_NOTHING_FROM_OUTSIDE`.
/// The IDS templates have their own escaping tests in `endpoints::ids`.
#[test]
fn every_template_is_checked() {
    fn walk(root: &Path, dir: &Path, found: &mut Vec<String>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(root, &path, found);
            } else {
                let name = path.strip_prefix(root).unwrap().to_string_lossy();
                found.push(name.replace('\\', "/"));
            }
        }
    }
    let root = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/templates"));
    let mut found = Vec::new();
    walk(root, root, &mut found);
    let missing: Vec<_> = found
        .iter()
        .filter(|name| !name.starts_with("ids/"))
        .filter(|name| {
            !TESTED.contains(&name.as_str()) && !PRINT_NOTHING_FROM_OUTSIDE.contains(&name.as_str())
        })
        .collect();
    assert!(missing.is_empty(), "templates without a check: {missing:?}");
    for name in TESTED.iter().chain(PRINT_NOTHING_FROM_OUTSIDE) {
        assert!(found.contains(&name.to_string()), "{name} does not exist");
    }
}

/// The rule does not depend on a template's name: a template made from a string escapes too.
#[test]
fn every_template_escapes_html() {
    let html = templates()
        .render_str("{{ value }}", context! { value => "<b>" })
        .unwrap();
    assert_eq!(html, "&lt;b&gt;");
}

#[test]
fn layout_and_feedback_form() {
    let html = render(
        "feedback.jinja",
        context! {
            user_info => admin(),
            flashed_messages => json!([{ "class": "alert alert-info", "message": x("flashed_message") }]),
            all_controllers => json!([[9000010, x("controller_name")]]),
        },
    );
    assert_escaped(
        "_layout.jinja",
        &html,
        &["user_first_name", "user_last_name", "flashed_message"],
    );
    assert_escaped("feedback.jinja", &html, &["controller_name"]);
}

#[test]
fn error_page() {
    let html = render("_error.jinja", context! { error => x("error") });
    assert_escaped("_error.jinja", &html, &["error"]);
}

#[test]
fn admin_feedback() {
    let feedback = |id: u32, action: &str| {
        json!({
            "id": id,
            "controller": x("controller"),
            "submitter_cid": 9000001,
            "first_name": x("first_name"),
            "last_name": x("last_name"),
            "position": x("position"),
            "rating": x("rating"),
            "comments": x("comments"),
            "email": x("email"),
            "contact_me": true,
            "created_date": DATE,
            "reviewer_action": action,
        })
    };
    let html = render(
        "admin/feedback.jinja",
        context! {
            user_info => admin(),
            pending_feedback => json!([feedback(1, "pending"), feedback(2, "archive")]),
            cid_names => BTreeMap::from([(9000001_u32, x("submitter_name"))]),
        },
    );
    assert_escaped(
        "admin/feedback.jinja",
        &html,
        &[
            "controller",
            "first_name",
            "last_name",
            "position",
            "rating",
            "comments",
            "email",
            "submitter_name",
        ],
    );
}

#[test]
fn admin_visitor_applications() {
    let html = render(
        "admin/visitor_applications.jinja",
        context! {
            user_info => admin(),
            requests => json!([{
                "id": 1,
                "cid": 9000001,
                "first_name": x("first_name"),
                "last_name": x("last_name"),
                "rating": 5,
                "home_facility": x("home_facility"),
                "date": DATE,
            }]),
            already_visiting => BTreeMap::from([(9000001_u32, x("already_visiting"))]),
        },
    );
    assert_escaped(
        "admin/visitor_applications.jinja",
        &html,
        &[
            "first_name",
            "last_name",
            "home_facility",
            "already_visiting",
        ],
    );
}

#[test]
fn controller_page() {
    let html = render(
        "controller/controller.jinja",
        context! {
            user_info => admin(),
            controller => json!({
                "cid": 9000010,
                "first_name": x("first_name"),
                "last_name": x("last_name"),
                "operating_initials": x("operating_initials"),
                "discord_id": x("discord_id"),
                "is_on_roster": true,
                "home_facility": "ZDV",
                "join_date": x("join_date"),
                "loa_until": x("loa_until"),
            }),
            rating_str => "S3",
            roles => json!([x("role")]),
            settable_roles => json!(["ATM"]),
            certifications => json!([{ "name": x("cert_name"), "value": "certified" }]),
            solo_certs => json!([{
                "id": 1,
                "cid": 9000010,
                "issued_by": 9000001,
                "position": x("solo_position"),
                "reported": false,
                "created_date": DATE,
                "expiration_date": DATE,
            }]),
            all_controllers => BTreeMap::from([(9000001_u32, (x("issuer_first"), x("issuer_last")))]),
            training_perms => json!({ "can_grant_cert_solos": true, "can_grant_rating_solos": true }),
            staff_notes => json!([{
                "id": 1,
                "by": x("note_by"),
                "by_cid": 1000001,
                "date": DATE,
                "comment": x("note_comment"),
            }]),
            feedback => json!([{
                "submitter_cid": 9000001,
                "position": x("feedback_position"),
                "rating": x("feedback_rating"),
                "created_date": DATE,
                "comments": x("feedback_comments"),
            }]),
        },
    );
    assert_escaped(
        "controller/controller.jinja",
        &html,
        &[
            "first_name",
            "last_name",
            "operating_initials",
            "discord_id",
            "join_date",
            "loa_until",
            "role",
            "cert_name",
            "solo_position",
            "issuer_first",
            "issuer_last",
            "note_by",
            "note_comment",
            "feedback_position",
            "feedback_rating",
            "feedback_comments",
        ],
    );
}

#[test]
fn controller_history() {
    let html = render(
        "controller/history.jinja",
        context! {
            vatsim_info => json!({
                "id": x("vatsim_id"),
                "rating": x("vatsim_rating"),
                "pilot_rating": 0,
                "military_rating": 0,
                "reg_date": DATE,
                "last_rating_change": DATE,
            }),
            controller_info => json!({
                "last_activity": x("last_activity"),
                "flag_name_privacy": false,
                "last_competency_date": DATE,
                "promotion_eligible": false,
                "transfer_eligible": false,
                "is_mentor": false,
                "is_sup_ins": false,
                "last_promotion": DATE,
                "roles": [{ "role": x("role"), "facility": x("role_facility"), "created_at": DATE }],
                "visiting_facilities": [{ "facility": x("visiting_facility"), "created_at": DATE }],
            }),
            rating_history => json!([{
                "grantor": x("grantor"),
                "created_at": DATE,
                "from": x("from"),
                "to": x("to"),
            }]),
        },
    );
    assert_escaped(
        "controller/history.jinja",
        &html,
        &[
            "vatsim_id",
            "vatsim_rating",
            "last_activity",
            "role",
            "role_facility",
            "visiting_facility",
            "grantor",
            "from",
            "to",
        ],
    );
}

/// VATUSA's notes are HTML: formatting stays, script goes. The site's own notes are text.
#[test]
fn training_notes() {
    let records = json!([
        {
            "type": "VatusaRecord",
            "id": 1,
            "position": x("position"),
            "session_date": x("session_date"),
            "duration": x("duration"),
            "instructor_id": 2,
            "notes": "<b>Good</b> session<br>next<script>vatusa_notes</script><img src=\"x\" onerror=\"run()\">",
        },
        {
            "type": "AuxData",
            "id": 2,
            "position": x("aux_position"),
            "session_date": x("aux_date"),
            "trainer": 3,
            "notes": x("aux_notes"),
        },
    ]);
    let trainers = BTreeMap::from([(2_u32, x("instructor")), (3_u32, x("trainer"))]);
    for name in [
        "controller/training_notes.jinja",
        "user/training_notes.jinja",
    ] {
        let html = render(
            name,
            context! {
                user_info => admin(),
                all_training_data => &records,
                trainers => &trainers,
            },
        );
        assert_escaped(
            name,
            &html,
            &[
                "position",
                "session_date",
                "duration",
                "instructor",
                "aux_position",
                "aux_date",
                "aux_notes",
                "trainer",
            ],
        );
        assert!(html.contains("<b>Good</b> session<br>next"), "{name}");
        assert!(!html.contains("vatusa_notes"), "{name}");
        assert!(!html.contains("onerror"), "{name}");
    }
}

#[test]
fn event_page() {
    let html = render(
        "events/event.jinja",
        context! {
            user_info => admin(),
            event => json!({
                "id": 100,
                "name": x("event_name"),
                "start": DATE,
                "end": DATE,
                "description": "<b>Bold</b> text<script>event_description</script>",
                "image_url": x("image_url"),
                "published": true,
            }),
            is_event_staff => true,
            event_not_over => true,
            is_on_roster => true,
            self_register => json!({ "notes": x("self_notes") }),
            self_assigned => false,
            assigned_split => json!({ "id": 1, "name": x("assigned_split") }),
            cic_positions => json!([{
                "id": 1,
                "category": x("cic_category"),
                "cid": null,
                "controller": x("cic_controller"),
            }]),
            position_categories => json!([x("category")]),
            positions => json!([{
                "id": 1,
                "category": x("category"),
                "name": x("position_name"),
                "controller": x("position_controller"),
                "cid": 9000010,
            }]),
            positions_raw => json!([{ "id": 1, "category": x("category"), "name": x("position_name") }]),
            any_pools => BTreeMap::from([(
                x("category"),
                json!([{ "controller": x("pool_controller"), "rank": 1, "is_assigned": false }]),
            )]),
            registrations => json!([{
                "cid": 9000010,
                "controller": x("registration_controller"),
                "is_visitor": true,
                "is_assigned": false,
                "certs": [{ "label": x("cert_label"), "solo": false }],
                "withdrawn_at": null,
                "choice_1": x("choice_1"),
                "choice_2": x("choice_2"),
                "choice_3": x("choice_3"),
                "notes": x("registration_notes"),
            }]),
            signup_controllers => json!([[9000010, x("signup_name")]]),
            all_controllers => json!([[9000011, x("all_name")]]),
            enroute_splits => json!([{ "id": 1, "name": x("split_name") }]),
            cic_category_max_length => 32,
        },
    );
    assert_escaped(
        "events/event.jinja",
        &html,
        &[
            "event_name",
            "image_url",
            "self_notes",
            "assigned_split",
            "cic_category",
            "category",
            "position_name",
            "pool_controller",
            "registration_controller",
            "cert_label",
            "choice_1",
            "choice_2",
            "choice_3",
            "registration_notes",
            "signup_name",
            "all_name",
            "split_name",
        ],
    );
    // the description keeps its formatting and loses its script; the edit form shows it as text
    assert!(html.contains("<b>Bold</b> text"));
    assert!(!html.contains(&x("event_description")));
    assert!(html.contains(&escaped("event_description")));
}

#[test]
fn upcoming_events() {
    let html = render(
        "events/upcoming_events_snippet.jinja",
        context! {
            events => json!([{
                "id": 1,
                "name": x("name"),
                "start": DATE,
                "end": DATE,
                "image_url": x("image_url"),
            }]),
        },
    );
    assert_escaped(
        "events/upcoming_events_snippet.jinja",
        &html,
        &["name", "image_url"],
    );
}

#[test]
fn admin_no_show_list() {
    let html = render(
        "admin/no_show_list.jinja",
        context! {
            user_info => admin(),
            filtering => x("filtering"),
            no_shows => json!([{
                "id": 1,
                "cid": 9000010,
                "reported_by": 1000001,
                "entry_type": x("entry_type"),
                "created_date": DATE,
                "notes": x("notes"),
            }]),
            cid_name_name => BTreeMap::from([
                (9000010_u32, (x("first_name"), x("last_name"))),
                (1000001_u32, (x("reporter_first"), x("reporter_last"))),
            ]),
        },
    );
    assert_escaped(
        "admin/no_show_list.jinja",
        &html,
        &[
            "filtering",
            "entry_type",
            "notes",
            "first_name",
            "last_name",
            "reporter_first",
            "reporter_last",
        ],
    );
}

#[test]
fn admin_audit_log() {
    let html = render(
        "admin/audit_log.jinja",
        context! {
            user_info => admin(),
            logs => json!([{ "created_date": DATE, "message": x("message") }]),
        },
    );
    assert_escaped("admin/audit_log.jinja", &html, &["message"]);
}

#[test]
fn admin_logs() {
    let html = render(
        "admin/logs.jinja",
        context! {
            user_info => admin(),
            line_count => 100,
            logs => json!({
                "vzdv_site.log": [x("site_line"), "second line"],
                "vzdv_tasks.log": [x("tasks_line")],
                "vzdv_bot.log": [x("bot_line")],
            }),
        },
    );
    assert_escaped(
        "admin/logs.jinja",
        &html,
        &["site_line", "tasks_line", "bot_line"],
    );
    // still one line per log line
    assert!(html.contains(&format!("{}<br>second line", escaped("site_line"))));
}

#[test]
fn admin_activity_report() {
    let html = render(
        "admin/activity_report.jinja",
        context! {
            months => x("months"),
            now_utc => DATE,
            rated_violations => json!([{
                "name": x("rated_name"),
                "cid": 1,
                "home": true,
                "join_date": x("join_date"),
                "minutes_online": 90,
            }]),
            unrated_violations => json!([{
                "name": x("unrated_name"),
                "cid": 2,
                "home": false,
                "join_date": DATE,
            }]),
        },
    );
    assert_escaped(
        "admin/activity_report.jinja",
        &html,
        &["months", "rated_name", "join_date", "unrated_name"],
    );
}

#[test]
fn admin_emails() {
    let template = |name: &str| json!({ "subject": x(&format!("{name}_subject")), "body": x(&format!("{name}_body")) });
    let html = render(
        "admin/emails.jinja",
        context! {
            user_info => admin(),
            visitor_accepted => template("accepted"),
            visitor_denied => template("denied"),
            visitor_removed => template("removed"),
            currency_required => template("currency"),
            all_controllers => json!([{ "cid": 1, "first_name": x("first_name"), "last_name": x("last_name") }]),
        },
    );
    assert_escaped(
        "admin/emails.jinja",
        &html,
        &[
            "accepted_subject",
            "accepted_body",
            "denied_subject",
            "denied_body",
            "removed_subject",
            "removed_body",
            "currency_subject",
            "currency_body",
            "first_name",
            "last_name",
        ],
    );
}

#[test]
fn admin_resources() {
    let html = render(
        "admin/resources.jinja",
        context! {
            user_info => admin(),
            categories => json!([x("category_option")]),
            categories_with_initials => json!([]),
            resources => json!([
                {
                    "id": 1,
                    "category": x("category"),
                    "name": x("name"),
                    "file_name": null,
                    "link": x("link"),
                    "updated": DATE,
                    "initials_since": null,
                },
                {
                    "id": 2,
                    "category": "General",
                    "name": "File",
                    "file_name": x("file_name"),
                    "link": null,
                    "updated": DATE,
                    "initials_since": null,
                },
            ]),
        },
    );
    assert_escaped(
        "admin/resources.jinja",
        &html,
        &["category_option", "category", "name", "link", "file_name"],
    );
}

#[test]
fn admin_resource_initials() {
    let html = render(
        "admin/resource_initials.jinja",
        context! {
            user_info => admin(),
            roster_count => 10,
            expanded_resource => 1,
            groups => json!([{
                "name": x("group_name"),
                "category": "General",
                "resources": [{
                    "id": 1,
                    "name": x("resource_name"),
                    "version_posted": DATE,
                    "initials_since": null,
                    "initialed": [{
                        "cid": 1,
                        "first_name": x("initialed_first"),
                        "last_name": x("initialed_last"),
                        "status": { "state": "current", "date": DATE },
                    }],
                    "outstanding": [{
                        "cid": 2,
                        "first_name": x("outstanding_first"),
                        "last_name": x("outstanding_last"),
                        "status": { "state": "outdated", "date": DATE },
                    }],
                }],
            }]),
            controllers => json!([{
                "cid": 3,
                "first_name": x("controller_first"),
                "last_name": x("controller_last"),
                "rating": 5,
                "progress": [{ "initialed": 1, "total": 2 }],
                "outstanding_count": 1,
                "outstanding": [{
                    "category": x("outstanding_category"),
                    "resources": [{
                        "name": x("outstanding_resource"),
                        "status": { "state": "outdated", "date": DATE },
                    }],
                }],
            }]),
        },
    );
    assert_escaped(
        "admin/resource_initials.jinja",
        &html,
        &[
            "group_name",
            "resource_name",
            "initialed_first",
            "initialed_last",
            "outstanding_first",
            "outstanding_last",
            "controller_first",
            "controller_last",
            "outstanding_category",
            "outstanding_resource",
        ],
    );
}

#[test]
fn admin_solo_cert_list() {
    let html = render(
        "admin/solo_cert_list.jinja",
        context! {
            user_info => admin(),
            solo_certs => json!([{
                "cid": 1,
                "issued_by": 2,
                "position": x("position"),
                "reported": false,
                "created_date": DATE,
                "expiration_date": DATE,
            }]),
            cids_and_names => BTreeMap::from([
                (1_u32, (x("first_name"), x("last_name"))),
                (2_u32, (x("issuer_first"), x("issuer_last"))),
            ]),
        },
    );
    assert_escaped(
        "admin/solo_cert_list.jinja",
        &html,
        &[
            "position",
            "first_name",
            "last_name",
            "issuer_first",
            "issuer_last",
        ],
    );
}

#[test]
fn admin_off_roster_list() {
    let html = render(
        "admin/off_roster_list.jinja",
        context! {
            user_info => admin(),
            controllers => json!([{ "cid": 1, "first_name": x("first_name"), "last_name": x("last_name"), "rating": 5 }]),
        },
    );
    assert_escaped(
        "admin/off_roster_list.jinja",
        &html,
        &["first_name", "last_name"],
    );
}

#[test]
fn airspace_flights() {
    let html = render(
        "airspace/flights.jinja",
        context! {
            flights => json!([{
                "pilot_cid": 1,
                "callsign": x("callsign"),
                "pilot_name": x("pilot_name"),
                "departure": x("departure"),
                "arrival": x("arrival"),
                "altitude": x("altitude"),
                "speed": 250,
            }]),
        },
    );
    assert_escaped(
        "airspace/flights.jinja",
        &html,
        &["callsign", "pilot_name", "departure", "arrival", "altitude"],
    );
}

#[test]
fn airspace_pilot_glance() {
    let html = render(
        "airspace/pilot_glance_data.jinja",
        context! {
            airport => x("airport"),
            glance_data => json!([{
                "callsign": x("callsign"),
                "aircraft": x("aircraft"),
                "time_piloting": x("time_piloting"),
                "time_controlling": "1h",
                "transponder": x("transponder"),
                "assigned_transponder": x("assigned_transponder"),
            }]),
        },
    );
    assert_escaped(
        "airspace/pilot_glance_data.jinja",
        &html,
        &[
            "airport",
            "callsign",
            "aircraft",
            "time_piloting",
            "transponder",
            "assigned_transponder",
        ],
    );
}

/// The runway table is HTML from another site: formatting stays, script goes.
#[test]
fn airspace_kden_data() {
    let html = render(
        "airspace/kden_data.jinja",
        context! {
            weather => json!({ "conditions": "VFR", "visibility": null, "ceiling": null, "raw": x("metar") }),
            wind => x("wind"),
            runway_config => x("runway_config"),
            departing => x("departing"),
            landing => x("landing"),
            runway_selection => json!([["<b>North</b><script>runway_cell</script>", "35L", "SID"]]),
            wind_components => json!([{ "runway": x("runway"), "head": 1, "tail": 0, "cross": 2 }]),
            real_world => json!([{ "type": "arr", "code": x("atis_code"), "datis": x("datis") }]),
        },
    );
    assert_escaped(
        "airspace/kden_data.jinja",
        &html,
        &[
            "metar",
            "wind",
            "runway_config",
            "departing",
            "landing",
            "runway",
            "atis_code",
            "datis",
        ],
    );
    assert!(html.contains("<b>North</b>"));
    assert!(!html.contains("runway_cell"));
}

#[test]
fn airspace_weather() {
    let html = render(
        "airspace/weather.jinja",
        context! {
            weather => json!([{
                "name": x("name"),
                "raw": x("raw"),
                "conditions": "VFR",
                "visibility": x("visibility"),
                "ceiling": null,
            }]),
        },
    );
    assert_escaped(
        "airspace/weather.jinja",
        &html,
        &["name", "raw", "visibility"],
    );
}

/// Values in the page's script blocks are JSON that cannot end the script element.
#[test]
fn airspace_splits() {
    let splits_json = crate::endpoints::airspace::json_for_script_block(&json!({
        "splits": { "</script><script>split_config</script>": { "high": {}, "low": {} } }
    }))
    .unwrap();
    let html = render(
        "airspace/splits.jinja",
        context! {
            user_info => admin(),
            can_create_split => true,
            current_split => "</script><script>current_split</script>",
            event_split => x("event_split"),
            split_names => json!([x("split_name")]),
            splits_json => splits_json,
            geojson_url => "/static/zdv.geojson?v=1",
            carto_key => "key\"</script><script>carto_key</script>",
        },
    );
    assert_escaped(
        "airspace/splits.jinja",
        &html,
        &["event_split", "split_name"],
    );
    for name in ["split_config", "current_split", "carto_key"] {
        assert!(!html.contains(&x(name)), "{name} is printed as HTML");
        assert!(
            html.contains(&format!("\\u003cscript\\u003e{name}\\u003c/script\\u003e")),
            "{name} is not in the page as JSON"
        );
    }
    assert!(html.contains(
        r#"<script type="application/json" id="geojson-url">"/static/zdv.geojson?v=1"</script>"#
    ));
}

#[test]
fn facility_activity() {
    let html = render(
        "facility/activity.jinja",
        context! {
            user_info => admin(),
            activity_data => json!([{
                "name": x("name"),
                "ois": x("ois"),
                "loa_until": x("loa_until"),
                "cid": 1,
                "rating": 5,
                "violation": true,
                "loa": false,
                "months": [{ "value": 90, "position": 0 }],
            }]),
            totals => json!([90]),
        },
    );
    assert_escaped(
        "facility/activity.jinja",
        &html,
        &["name", "ois", "loa_until"],
    );
}

#[test]
fn facility_aliasref() {
    let html = render(
        "facility/aliasref.jinja",
        context! {
            alias_ref => json!([[
                x("h1"),
                [["__root__", [x("root_command")]], [x("h2"), [x("command")]]],
            ]]),
        },
    );
    assert_escaped(
        "facility/aliasref.jinja",
        &html,
        &["h1", "root_command", "h2", "command"],
    );
}

#[test]
fn facility_resources() {
    let html = render(
        "facility/resources.jinja",
        context! {
            user_info => admin(),
            categories => json!(["General"]),
            resources => json!([{
                "id": 1,
                "category": "General",
                "name": x("name"),
                "file_name": null,
                "link": x("link"),
                "updated": DATE,
            }]),
            initial_status => json!({}),
            progress => json!({}),
            total_progress => json!({ "initialed": 0, "total": 0 }),
        },
    );
    assert_escaped("facility/resources.jinja", &html, &["name", "link"]);
}

#[test]
fn facility_roster() {
    let html = render(
        "facility/roster.jinja",
        context! {
            user_info => admin(),
            controllers => json!([{
                "cid": 1,
                "operating_initials": x("ois"),
                "first_name": x("first_name"),
                "last_name": x("last_name"),
                "is_home": false,
                "rating": x("rating"),
                "roles": x("roles"),
                "loa_until": null,
                "certs": [{ "name": x("cert"), "value": "certified" }],
            }]),
        },
    );
    assert_escaped(
        "facility/roster.jinja",
        &html,
        &["ois", "first_name", "last_name", "rating", "roles", "cert"],
    );
}

#[test]
fn facility_staff() {
    let html = render(
        "facility/staff.jinja",
        context! {
            staff => json!([{
                "name": "Air Traffic Manager",
                "short": "ATM",
                "description": "Manages the facility.",
                "email": x("email"),
                "controllers": [{ "first_name": x("first_name"), "last_name": x("last_name") }],
            }]),
        },
    );
    assert_escaped(
        "facility/staff.jinja",
        &html,
        &["email", "first_name", "last_name"],
    );
}

#[test]
fn facility_visitor_application_form() {
    let html = render(
        "facility/visitor_application_form.jinja",
        context! {
            controller_info => json!({ "rating": 5, "facility": x("facility") }),
            checklist => json!({ "visiting": true }),
            pending_request => false,
        },
    );
    assert_escaped(
        "facility/visitor_application_form.jinja",
        &html,
        &["facility"],
    );
    let html = render(
        "facility/visitor_application_form.jinja",
        context! { error => x("error") },
    );
    assert_escaped("facility/visitor_application_form.jinja", &html, &["error"]);
}

#[test]
fn homepage_snippets() {
    let html = render(
        "homepage/cotm.jinja",
        context! { cotm => json!([{ "name": x("name"), "hours": 1, "minutes": 2 }]) },
    );
    assert_escaped("homepage/cotm.jinja", &html, &["name"]);

    let html = render(
        "homepage/online_controllers.jinja",
        context! {
            online => json!([{
                "badge_color": "ctr",
                "badge_content": "CTR",
                "c": {
                    "callsign": x("callsign"),
                    "name": x("name"),
                    "cid": 1,
                    "online_for": "1h",
                    "frequency": x("frequency"),
                },
            }]),
        },
    );
    assert_escaped(
        "homepage/online_controllers.jinja",
        &html,
        &["callsign", "name", "frequency"],
    );

    let html = render(
        "homepage/weather.jinja",
        context! { weather => json!([{ "name": x("name"), "raw": x("raw"), "conditions": "VFR" }]) },
    );
    assert_escaped("homepage/weather.jinja", &html, &["name", "raw"]);
}

#[test]
fn user_discord() {
    let html = render(
        "user/discord.jinja",
        context! {
            user_info => admin(),
            join_link => x("join_link"),
            oauth_link => x("oauth_link"),
            discord_id => false,
        },
    );
    assert_escaped("user/discord.jinja", &html, &["join_link", "oauth_link"]);
}
