//! Endpoints for editing and controlling aspects of the site.

use crate::{
    flashed_messages::{self, MessageLevel, push_flashed_message},
    shared::{
        AppError, AppState, CacheEntry, InitialStatus, SESSION_USER_INFO_KEY, StaffChange,
        UserInfo, is_user_member_of, latest_initials, post_audit, record_log, reject_if_not_in,
        remove_controller_from_roster,
    },
    vatusa::{self, add_visiting_controller},
};
use axum::{
    Form, Router,
    extract::{DefaultBodyLimit, Json, Multipart, Path, Request, State},
    http::Method,
    middleware::{self, Next},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{delete, get, post},
};
use axum_extra::extract::{Form as ExtraForm, Query};
use chrono::{DateTime, Utc};
use itertools::Itertools;
use log::{debug, error, info, warn};
use minijinja::context;
use reqwest::StatusCode;
use rev_buf_reader::RevBufReader;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::Row;
use std::{collections::HashMap, io::BufRead, path::Path as FilePath, sync::Arc, time::Instant};
use tower_http::limit::RequestBodyLimitLayer;
use tower_sessions::Session;
use uuid::Uuid;
use vzdv::{
    ControllerRating, GENERAL_HTTP_CLIENT, PermissionsGroup,
    email::{self, send_mail},
    generate_operating_initials_for, get_controller_cids_and_names, retrieve_all_in_use_ois,
    sql::{
        self, Activity, Controller, Feedback, FeedbackForReview, Log, NoShow, Resource, SoloCert,
        SopInitial, VisitorRequest,
    },
    vatusa::{get_multiple_controller_info, get_multiple_controller_names},
};

/// Page for managing controller feedback.
///
/// Feedback must be reviewed by staff before being posted to Discord.
///
/// Admin staff members only.
async fn page_feedback(
    State(state): State<Arc<AppState>>,
    session: Session,
) -> Result<Response, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    if let Some(redirect) = reject_if_not_in(&state, &user_info, PermissionsGroup::Admin).await {
        return Ok(redirect.into_response());
    }
    let pending_feedback: Vec<FeedbackForReview> =
        sqlx::query_as(sql::GET_PENDING_FEEDBACK_FOR_REVIEW)
            .fetch_all(&state.db)
            .await?;
    let cid_names = get_multiple_controller_names(
        &pending_feedback
            .iter()
            .filter(|pf| pf.reviewer_action == "pending")
            .map(|pf| pf.submitter_cid)
            .collect::<Vec<_>>(),
    )
    .await;
    let flashed_messages = flashed_messages::drain_flashed_messages(session).await?;
    let template = state.templates.get_template("admin/feedback.jinja")?;
    let rendered = template.render(context! {
        user_info,
        flashed_messages,
        pending_feedback,
        cid_names,
    })?;
    Ok(Html(rendered).into_response())
}

#[derive(Debug, Deserialize)]
struct FeedbackReviewForm {
    id: u32,
    action: String,
}

/// Handler for staff members taking action on feedback.
///
/// Admin staff members only.
async fn post_feedback_form_handle(
    State(state): State<Arc<AppState>>,
    session: Session,
    Form(feedback_form): Form<FeedbackReviewForm>,
) -> Result<Redirect, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    if let Some(redirect) = reject_if_not_in(&state, &user_info, PermissionsGroup::Admin).await {
        return Ok(redirect);
    }
    let user_info = user_info.unwrap();
    let db_feedback: Option<Feedback> = sqlx::query_as(sql::GET_FEEDBACK_BY_ID)
        .bind(feedback_form.id)
        .fetch_optional(&state.db)
        .await?;
    if let Some(feedback) = db_feedback {
        if feedback_form.action == "Archive" {
            sqlx::query(sql::UPDATE_FEEDBACK_TAKE_ACTION)
                .bind(user_info.cid)
                .bind("archive")
                .bind(false)
                .bind(feedback_form.id)
                .execute(&state.db)
                .await?;
            record_log(
                format!("{} archived feedback {}", user_info.cid, feedback.id),
                &state.db,
                true,
            )
            .await?;
            flashed_messages::push_flashed_message(
                session,
                MessageLevel::Success,
                "Feedback archived",
            )
            .await?;
        } else if feedback_form.action == "Delete" {
            sqlx::query(sql::DELETE_FROM_FEEDBACK)
                .bind(feedback_form.id)
                .execute(&state.db)
                .await?;
            record_log(
                format!(
                    "{} deleted {} feedback {} for {} by {}",
                    user_info.cid,
                    feedback.rating,
                    feedback.id,
                    feedback.controller,
                    feedback.submitter_cid
                ),
                &state.db,
                true,
            )
            .await?;
            flashed_messages::push_flashed_message(
                session,
                MessageLevel::Success,
                "Feedback deleted",
            )
            .await?;
        } else if feedback_form.action == "Post to Discord" {
            let controller: Option<Controller> = sqlx::query_as(sql::GET_CONTROLLER_BY_CID)
                .bind(feedback.controller)
                .fetch_optional(&state.db)
                .await?;
            GENERAL_HTTP_CLIENT
                .post(&state.config.discord.webhooks.feedback)
                .json(&json!({
                    "content": "",
                    "embeds": [{
                        "title": "Feedback received",
                        "fields": [
                            {
                                "name": "Controller",
                                "value": controller.map(|c| format!("{} {}", c.first_name, c.last_name)).unwrap_or_default()
                            },
                            {
                                "name": "Position",
                                "value": feedback.position
                            },
                            {
                                "name": "Rating",
                                "value": match feedback.rating.as_str() {
                                    "excellent" => "Excellent",
                                    "good" => "Good",
                                    "fair" => "Fair",
                                    "poor" => "Poor",
                                    _ => "?"
                                }
                            },
                            {
                                "name": "Comments",
                                "value": feedback.comments
                            }
                        ]
                    }]
                }))
                .send()
                .await?;
            record_log(
                format!(
                    "{} submitted feedback {} to Discord",
                    user_info.cid, feedback.id
                ),
                &state.db,
                true,
            )
            .await?;
            sqlx::query(sql::UPDATE_FEEDBACK_TAKE_ACTION)
                .bind(user_info.cid)
                .bind("post")
                .bind(true)
                .bind(feedback_form.id)
                .execute(&state.db)
                .await?;
            flashed_messages::push_flashed_message(
                session,
                MessageLevel::Success,
                "Feedback shared",
            )
            .await?;
        } else if feedback_form.action == "Silently approve" {
            sqlx::query(sql::UPDATE_FEEDBACK_TAKE_ACTION)
                .bind(user_info.cid)
                .bind("approve")
                .bind(false)
                .bind(feedback_form.id)
                .execute(&state.db)
                .await?;
            record_log(
                format!(
                    "{} silently-approved {} feedback {} for {} by {}",
                    user_info.cid,
                    feedback.rating,
                    feedback.id,
                    feedback.controller,
                    feedback.submitter_cid
                ),
                &state.db,
                true,
            )
            .await?;
            flashed_messages::push_flashed_message(
                session,
                MessageLevel::Success,
                "Feedback silently approved",
            )
            .await?;
        }
    } else {
        flashed_messages::push_flashed_message(session, MessageLevel::Error, "Feedback not found")
            .await?;
    }

    Ok(Redirect::to("/admin/feedback"))
}

#[derive(Debug, Deserialize)]
struct FeedbackEditForm {
    id: u32,
    comments: String,
}

async fn post_feedback_edited_form_handle(
    State(state): State<Arc<AppState>>,
    session: Session,
    Form(edit_form): Form<FeedbackEditForm>,
) -> Result<Redirect, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    if let Some(redirect) = reject_if_not_in(&state, &user_info, PermissionsGroup::Admin).await {
        return Ok(redirect);
    }
    let user_info = user_info.unwrap();
    let db_feedback: Option<Feedback> = sqlx::query_as(sql::GET_FEEDBACK_BY_ID)
        .bind(edit_form.id)
        .fetch_optional(&state.db)
        .await?;
    if db_feedback.is_some() {
        sqlx::query(sql::UPDATE_FEEDBACK_COMMENTS)
            .bind(edit_form.id)
            .bind(&edit_form.comments)
            .execute(&state.db)
            .await?;
        flashed_messages::push_flashed_message(
            session,
            MessageLevel::Info,
            "Feedback comments updated",
        )
        .await?;
        record_log(
            format!(
                "{} updated feedback {} comments",
                user_info.cid, edit_form.id
            ),
            &state.db,
            true,
        )
        .await?;
    } else {
        flashed_messages::push_flashed_message(session, MessageLevel::Error, "Unknown feedback ID")
            .await?;
        warn!(
            "{} tried to edit unknown feedback {}",
            user_info.cid, edit_form.id
        );
    }
    Ok(Redirect::to("/admin/feedback"))
}

/// Page to set email templates and send emails.
///
/// Admin staff members only.
async fn page_emails(
    State(state): State<Arc<AppState>>,
    session: Session,
) -> Result<Response, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    if let Some(redirect) = reject_if_not_in(&state, &user_info, PermissionsGroup::Admin).await {
        return Ok(redirect.into_response());
    }
    let all_controllers: Vec<Controller> = sqlx::query_as(sql::GET_ALL_CONTROLLERS)
        .fetch_all(&state.db)
        .await?;
    let template = state.templates.get_template("admin/emails.jinja")?;
    let flashed_messages = flashed_messages::drain_flashed_messages(session).await?;
    let email_templates = email::query_templates(&state.db)
        .await
        .map_err(AppError::EmailError)?;
    let rendered = template.render(context! {
        user_info,
        all_controllers,
        flashed_messages,
        visitor_accepted => email_templates.visitor_accepted,
        visitor_denied => email_templates.visitor_denied,
        visitor_removed => email_templates.visitor_removed,
        currency_required => email_templates.currency_required,
    })?;
    Ok(Html(rendered).into_response())
}

#[derive(Debug, Deserialize)]
struct UpdateTemplateForm {
    name: String,
    subject: String,
    body: String,
}

/// Form submission to update an email template.
///
/// Admin staff members only.
async fn post_email_template_update(
    State(state): State<Arc<AppState>>,
    session: Session,
    Form(update_template_form): Form<UpdateTemplateForm>,
) -> Result<Redirect, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    if let Some(redirect) = reject_if_not_in(&state, &user_info, PermissionsGroup::Admin).await {
        return Ok(redirect);
    }
    // verify it's one of the templates
    if ![
        email::templates::VISITOR_ACCEPTED,
        email::templates::VISITOR_DENIED,
        email::templates::VISITOR_REMOVED,
        email::templates::CURRENCY_REQUIRED,
    ]
    .iter()
    .any(|&name| name == update_template_form.name)
    {
        flashed_messages::push_flashed_message(
            session,
            MessageLevel::Error,
            &format!("Unknown template name: {}", update_template_form.name),
        )
        .await?;
        return Ok(Redirect::to("/admin/emails"));
    }
    // save
    sqlx::query(sql::UPDATE_EMAIL_TEMPLATE)
        .bind(update_template_form.name)
        .bind(update_template_form.subject)
        .bind(update_template_form.body)
        .execute(&state.db)
        .await?;
    flashed_messages::push_flashed_message(session, MessageLevel::Info, "Email template updated")
        .await?;
    Ok(Redirect::to("/admin/emails"))
}

#[derive(Debug, Deserialize)]
struct ManualEmailForm {
    recipient: u32,
    template: String,
}

/// Form submission to manually send an email.
///
/// Admin staff members only.
async fn post_email_manual_send(
    State(state): State<Arc<AppState>>,
    session: Session,
    Form(manual_email_form): Form<ManualEmailForm>,
) -> Result<Response, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    if let Some(redirect) = reject_if_not_in(&state, &user_info, PermissionsGroup::Admin).await {
        return Ok(redirect.into_response());
    }
    let controller: Option<Controller> = sqlx::query_as(sql::GET_CONTROLLER_BY_CID)
        .bind(manual_email_form.recipient)
        .fetch_optional(&state.db)
        .await?;
    let controller = match controller {
        Some(c) => c,
        None => {
            flashed_messages::push_flashed_message(
                session,
                MessageLevel::Error,
                "Unknown controller",
            )
            .await?;
            return Ok(Redirect::to("/admin/emails").into_response());
        }
    };
    let controller_info = vatusa::get_controller_info(
        manual_email_form.recipient,
        Some(&state.config.vatsim.vatusa_api_key),
    )
    .await?;
    let email = match controller_info.email {
        Some(e) => e,
        None => {
            flashed_messages::push_flashed_message(
                session,
                MessageLevel::Error,
                "Could not get controller's email from VATUSA",
            )
            .await?;
            return Ok(Redirect::to("/admin/emails").into_response());
        }
    };
    record_log(
        format!(
            "{} sent {} email to {}",
            user_info.unwrap().cid,
            manual_email_form.template,
            manual_email_form.recipient
        ),
        &state.db,
        true,
    )
    .await?;
    send_mail(
        &state.config,
        &state.db,
        &format!("{} {}", controller.first_name, controller.last_name),
        &email,
        &manual_email_form.template,
        None,
    )
    .await
    .map_err(AppError::EmailError)?;
    flashed_messages::push_flashed_message(session, MessageLevel::Info, "Email sent").await?;
    Ok(Redirect::to("/admin/emails").into_response())
}

/// Page for logs.
///
/// Read the last hundred lines from each of the log files
/// and show them in the page.
///
/// Admin staff members only.
async fn page_logs(
    State(state): State<Arc<AppState>>,
    session: Session,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Response, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    if let Some(redirect) = reject_if_not_in(&state, &user_info, PermissionsGroup::Admin).await {
        return Ok(redirect.into_response());
    }
    let line_count: u64 = match params.get("lines") {
        Some(n) => match n.parse() {
            Ok(n) => n,
            Err(_) => {
                warn!("Error parsing 'lines' query param on logs page");
                100
            }
        },
        None => 100,
    };
    let rendered = render_logs_page(&state, &user_info, FilePath::new("."), line_count)?;
    Ok(Html(rendered).into_response())
}

/// Render the logs page with the last `line_count` lines of each log file in
/// `dir`, oldest first. The template gets each file's lines as a list and
/// escapes every line.
pub(crate) fn render_logs_page(
    state: &AppState,
    user_info: &Option<UserInfo>,
    dir: &FilePath,
    line_count: u64,
) -> Result<String, AppError> {
    let file_names = ["vzdv_site.log", "vzdv_tasks.log", "vzdv_bot.log"];
    let mut logs: HashMap<&str, Vec<String>> = HashMap::new();
    for name in file_names {
        let mut buffer = Vec::new();
        let file = match std::fs::File::open(dir.join(name)) {
            Ok(f) => f,
            Err(e) => {
                error!("Error reading log file: {e}");
                logs.insert(name, Vec::new());
                continue;
            }
        };
        let reader = RevBufReader::new(file);
        let mut by_line = reader.lines();
        for _ in 0..line_count {
            if let Some(line) = by_line.next() {
                let line = line.unwrap();
                buffer.push(line);
            } else {
                break;
            }
        }
        buffer.reverse();
        logs.insert(name, buffer);
    }

    let template = state.templates.get_template("admin/logs.jinja")?;
    Ok(template.render(context! { user_info, logs, line_count })?)
}

/// Page for managing visitor applications.
///
/// Admin staff members only.
async fn page_visitor_applications(
    State(state): State<Arc<AppState>>,
    session: Session,
) -> Result<Response, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    if let Some(redirect) = reject_if_not_in(&state, &user_info, PermissionsGroup::Admin).await {
        return Ok(redirect.into_response());
    }
    let requests: Vec<VisitorRequest> = sqlx::query_as(sql::GET_ALL_VISITOR_REQUESTS)
        .fetch_all(&state.db)
        .await?;
    let request_cids: Vec<_> = requests.iter().map(|request| request.cid).collect();
    let controller_info = get_multiple_controller_info(&request_cids).await;
    let already_visiting = request_cids.iter().fold(HashMap::new(), |mut map, cid| {
        let info = controller_info.iter().find(|&info| info.cid == *cid);
        if let Some(info) = info {
            let already_visiting: Vec<String> = info
                .visiting_facilities
                .as_ref()
                .map(|visiting| {
                    visiting
                        .iter()
                        .map(|visit| visit.facility.to_owned())
                        .collect()
                })
                .unwrap_or_default();
            map.insert(cid, already_visiting.join(", "));
        }
        map
    });

    let flashed_messages = flashed_messages::drain_flashed_messages(session).await?;
    let template = state
        .templates
        .get_template("admin/visitor_applications.jinja")?;
    let rendered = template.render(context! {
        user_info,
        flashed_messages,
        requests,
        already_visiting,
    })?;
    Ok(Html(rendered).into_response())
}

/// What an admin does with a visitor application. Any other `action` is refused before
/// the handler runs, so nothing else reaches the audit log.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum VisitorApplicationAction {
    Accept,
    Deny,
}

impl VisitorApplicationAction {
    fn as_str(self) -> &'static str {
        match self {
            Self::Accept => "accept",
            Self::Deny => "deny",
        }
    }
}

#[derive(Deserialize)]
struct VisitorApplicationActionForm {
    action: VisitorApplicationAction,
}

/// Form submission for managing visitor applications: a POST from the Accept and Deny
/// buttons, with `action` in the body.
///
/// Admin staff members only.
async fn post_visitor_application_action(
    State(state): State<Arc<AppState>>,
    session: Session,
    Path(id): Path<u32>,
    Form(action_form): Form<VisitorApplicationActionForm>,
) -> Result<Redirect, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    if let Some(redirect) = reject_if_not_in(&state, &user_info, PermissionsGroup::Admin).await {
        return Ok(redirect);
    }
    let user_info = user_info.unwrap();
    let request: Option<VisitorRequest> = sqlx::query_as(sql::GET_VISITOR_REQUEST_BY_ID)
        .bind(id)
        .fetch_optional(&state.db)
        .await?;
    let request = match request {
        Some(r) => r,
        None => {
            flashed_messages::push_flashed_message(
                session,
                MessageLevel::Error,
                "Visitor application not found",
            )
            .await?;
            return Ok(Redirect::to("/admin/visitor_applications"));
        }
    };
    let controller_info =
        vatusa::get_controller_info(request.cid, Some(&state.config.vatsim.vatusa_api_key)).await?;
    record_log(
        format!(
            "{} taking action {} on visitor request {id} for {} {} ({})",
            user_info.cid,
            action_form.action.as_str(),
            controller_info.first_name,
            controller_info.last_name,
            request.cid
        ),
        &state.db,
        true,
    )
    .await?;

    if action_form.action == VisitorApplicationAction::Accept {
        let mut change = StaffChange::start(
            &state.db,
            user_info.cid,
            request.cid,
            "POST /admin/visitor_applications/{id}",
        )
        .await;
        // add to roster in VATUSA
        add_visiting_controller(request.cid, &state.config.vatsim.vatusa_api_key).await?;
        change.log_vatusa_accepted("added to the visiting roster");

        // update controller record now rather than waiting for the task sync
        sqlx::query(sql::SET_CONTROLLER_ON_ROSTER)
            .bind(request.cid)
            .bind(true)
            .execute(&state.db)
            .await?;
        change.log().await;

        // generate OIs
        let in_use = retrieve_all_in_use_ois(&state.db)
            .await
            .map_err(|e| AppError::GenericFallback("could not get OIs from DB", e))?;
        let new_ois = generate_operating_initials_for(
            &in_use,
            &controller_info.first_name,
            &controller_info.last_name,
        )
        .map_err(|e| AppError::GenericFallback("could not create new OIs", e))?;
        sqlx::query(sql::UPDATE_CONTROLLER_OIS)
            .bind(request.cid)
            .bind(&new_ois)
            .execute(&state.db)
            .await?;
        change.log().await;
        info!("New visitor {} given OIs {}", request.cid, new_ois);

        // inform if possible
        if let Some(email_address) = controller_info.email {
            send_mail(
                &state.config,
                &state.db,
                &format!("{} {}", request.first_name, request.last_name),
                &email_address,
                email::templates::VISITOR_ACCEPTED,
                None,
            )
            .await
            .map_err(AppError::EmailError)?;
            flashed_messages::push_flashed_message(
                session,
                MessageLevel::Success,
                "Visitor request accepted and the controller was emailed of the decision.",
            )
            .await?;
        } else {
            warn!("No email address found for {}", request.cid);
            flashed_messages::push_flashed_message(
                session,
                MessageLevel::Success,
                "Visitor request accepted, but their email could not be determined so no email was sent.",
            )
            .await?;
        }
    } else {
        // inform if possible
        if let Some(email_address) = controller_info.email {
            send_mail(
                &state.config,
                &state.db,
                &format!("{} {}", request.first_name, request.last_name),
                &email_address,
                email::templates::VISITOR_DENIED,
                None,
            )
            .await
            .map_err(AppError::EmailError)?;
            flashed_messages::push_flashed_message(
                session,
                MessageLevel::Success,
                "Visitor request denied and the controller was emailed of the decision.",
            )
            .await?;
        } else {
            warn!("No email address found for {}", request.cid);
            flashed_messages::push_flashed_message(
                session,
                MessageLevel::Success,
                "Visitor request denied, but their email could not be determined so no email was sent.",
            )
            .await?;
        }
    }

    // delete the request
    sqlx::query(sql::DELETE_VISITOR_REQUEST)
        .bind(id)
        .execute(&state.db)
        .await?;

    Ok(Redirect::to("/admin/visitor_applications"))
}

/// Page for managing the site's resource documents and links.
///
/// Named staff members only.
async fn page_resources(
    State(state): State<Arc<AppState>>,
    session: Session,
) -> Result<Response, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    if let Some(redirect) =
        reject_if_not_in(&state, &user_info, PermissionsGroup::NamedPosition).await
    {
        return Ok(redirect.into_response());
    }
    let resources: Vec<Resource> = sqlx::query_as(sql::GET_ALL_RESOURCES)
        .fetch_all(&state.db)
        .await?;
    let database_config = &state.config.database;
    let categories = &database_config.resource_category_ordering;
    let categories_with_initials: Vec<&String> = categories
        .iter()
        .filter(|c| database_config.category_needs_initials(c))
        .collect();
    let flashed_messages = flashed_messages::drain_flashed_messages(session).await?;
    let template = state.templates.get_template("admin/resources.jinja")?;
    let rendered = template.render(context! {
        user_info,
        flashed_messages,
        resources,
        categories,
        categories_with_initials,
    })?;
    Ok(Html(rendered).into_response())
}

/// API endpoint for deleting a resource.
///
/// Named staff members only.
async fn api_delete_resource(
    State(state): State<Arc<AppState>>,
    session: Session,
    Path(id): Path<u32>,
) -> Result<StatusCode, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    if !is_user_member_of(&state, &user_info, PermissionsGroup::NamedPosition).await {
        return Ok(StatusCode::FORBIDDEN);
    }
    let user_info = user_info.unwrap();
    let resource: Option<Resource> = sqlx::query_as(sql::GET_RESOURCE_BY_ID)
        .bind(id)
        .fetch_optional(&state.db)
        .await?;
    let resource = match resource {
        Some(r) => r,
        None => {
            warn!("{} tried to delete unknown resource {id}", user_info.cid);
            return Ok(StatusCode::NOT_FOUND);
        }
    };
    // delete all access records for this resource
    sqlx::query(sql::DELETE_SOP_ACCESS_FOR_RESOURCE)
        .bind(id)
        .execute(&state.db)
        .await?;
    // delete all initials for this resource
    sqlx::query(sql::DELETE_SOP_INITIALS_FOR_RESOURCE)
        .bind(id)
        .execute(&state.db)
        .await?;
    // delete the resource itself
    sqlx::query(sql::DELETE_RESOURCE_BY_ID)
        .bind(id)
        .execute(&state.db)
        .await?;
    let message = format!(
        "{} deleted resource {id} (name: {}, category: {})",
        user_info.cid, resource.name, resource.category
    );
    record_log(message.clone(), &state.db, true).await?;
    post_audit(&state.config, message);
    Ok(StatusCode::OK)
}

#[derive(Debug, Deserialize)]
struct ResourceInitialsQuery {
    /// Resource to show expanded.
    resource: Option<u32>,
}

/// Page showing which roster controllers have initialed the current version of each
/// resource listed on the Resources page.
///
/// Any staff members only.
async fn page_resource_initials(
    State(state): State<Arc<AppState>>,
    session: Session,
    Query(query): Query<ResourceInitialsQuery>,
) -> Result<Response, AppError> {
    #[derive(Serialize)]
    struct ControllerEntry<'a> {
        cid: u32,
        first_name: &'a str,
        last_name: &'a str,
        operating_initials: Option<&'a str>,
        status: InitialStatus,
    }

    #[derive(Serialize)]
    struct ResourceRow<'a> {
        id: u32,
        name: &'a str,
        version_posted: DateTime<Utc>,
        /// Set when the current version didn't need initialing again.
        initials_since: Option<DateTime<Utc>>,
        initialed: Vec<ControllerEntry<'a>>,
        outstanding: Vec<ControllerEntry<'a>>,
    }

    #[derive(Serialize)]
    struct CategoryGroup<'a> {
        name: &'a str,
        resources: Vec<ResourceRow<'a>>,
    }

    #[derive(Serialize)]
    struct CategoryProgress {
        initialed: usize,
        total: usize,
    }

    #[derive(Serialize)]
    struct OutstandingResource<'a> {
        name: &'a str,
        status: InitialStatus,
    }

    #[derive(Serialize)]
    struct OutstandingGroup<'a> {
        category: &'a str,
        resources: Vec<OutstandingResource<'a>>,
    }

    #[derive(Serialize)]
    struct ControllerRow<'a> {
        cid: u32,
        first_name: &'a str,
        last_name: &'a str,
        operating_initials: Option<&'a str>,
        rating: i8,
        is_visitor: bool,
        /// One entry per category, in the same order as the category groups.
        progress: Vec<CategoryProgress>,
        outstanding: Vec<OutstandingGroup<'a>>,
        outstanding_count: usize,
    }

    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    if let Some(redirect) = reject_if_not_in(&state, &user_info, PermissionsGroup::SomeStaff).await
    {
        return Ok(redirect.into_response());
    }
    let resources: Vec<Resource> = sqlx::query_as(sql::GET_ALL_RESOURCES)
        .fetch_all(&state.db)
        .await?;
    // same categories and order as the Resources page, less the ones that don't need
    // initials; empty categories are skipped
    let database_config = &state.config.database;
    let categories: Vec<(&str, Vec<&Resource>)> = database_config
        .resource_category_ordering
        .iter()
        .filter(|category| database_config.category_needs_initials(category))
        .map(|category| {
            let in_category: Vec<&Resource> = resources
                .iter()
                .filter(|r| &r.category == category)
                .sorted_by(|a, b| a.name.cmp(&b.name))
                .collect();
            (category.as_str(), in_category)
        })
        .filter(|(_, in_category)| !in_category.is_empty())
        .collect();
    let controllers: Vec<Controller> = sqlx::query_as(sql::GET_ALL_CONTROLLERS_ON_ROSTER)
        .fetch_all(&state.db)
        .await?;
    let controllers: Vec<&Controller> = controllers
        .iter()
        .sorted_by_key(|c| (c.last_name.to_lowercase(), c.first_name.to_lowercase()))
        .collect();
    let initials: Vec<SopInitial> = sqlx::query_as(sql::GET_ALL_SOP_INITIALS)
        .fetch_all(&state.db)
        .await?;
    let latest = latest_initials(&initials);
    let status_of = |controller: &Controller, resource: &Resource| {
        InitialStatus::new(
            latest.get(&(controller.cid, resource.id)).copied(),
            resource.initials_required_since(),
        )
    };

    let groups: Vec<CategoryGroup> = categories
        .iter()
        .map(|(category, in_category)| CategoryGroup {
            name: category,
            resources: in_category
                .iter()
                .map(|resource| {
                    let (initialed, outstanding) = controllers
                        .iter()
                        .map(|c| ControllerEntry {
                            cid: c.cid,
                            first_name: &c.first_name,
                            last_name: &c.last_name,
                            operating_initials: c.operating_initials.as_deref(),
                            status: status_of(c, resource),
                        })
                        .partition(|entry| entry.status.is_current());
                    ResourceRow {
                        id: resource.id,
                        name: &resource.name,
                        version_posted: resource.updated,
                        initials_since: resource.initials_since,
                        initialed,
                        outstanding,
                    }
                })
                .collect(),
        })
        .collect();
    let controller_rows: Vec<ControllerRow> = controllers
        .iter()
        .map(|c| {
            let mut progress = Vec::new();
            let mut outstanding = Vec::new();
            for (category, in_category) in &categories {
                let statuses: Vec<_> = in_category
                    .iter()
                    .map(|resource| (resource, status_of(c, resource)))
                    .collect();
                progress.push(CategoryProgress {
                    initialed: statuses.iter().filter(|(_, s)| s.is_current()).count(),
                    total: statuses.len(),
                });
                let missing: Vec<OutstandingResource> = statuses
                    .iter()
                    .filter(|(_, s)| !s.is_current())
                    .map(|(resource, status)| OutstandingResource {
                        name: &resource.name,
                        status: *status,
                    })
                    .collect();
                if !missing.is_empty() {
                    outstanding.push(OutstandingGroup {
                        category,
                        resources: missing,
                    });
                }
            }
            ControllerRow {
                cid: c.cid,
                first_name: &c.first_name,
                last_name: &c.last_name,
                operating_initials: c.operating_initials.as_deref(),
                rating: c.rating,
                is_visitor: c.home_facility != "ZDV",
                outstanding_count: outstanding.iter().map(|g| g.resources.len()).sum(),
                progress,
                outstanding,
            }
        })
        .collect();

    let template = state
        .templates
        .get_template("admin/resource_initials.jinja")?;
    let rendered = template.render(context! {
        user_info,
        groups,
        controllers => controller_rows,
        roster_count => controllers.len(),
        expanded_resource => query.resource,
    })?;
    Ok(Html(rendered).into_response())
}

/// Form submission for creating a new resource.
///
/// Named staff members only.
async fn post_new_resource(
    State(state): State<Arc<AppState>>,
    session: Session,
    mut form: Multipart,
) -> Result<Redirect, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    if let Some(redirect) =
        reject_if_not_in(&state, &user_info, PermissionsGroup::NamedPosition).await
    {
        return Ok(redirect);
    }
    let user_info = user_info.unwrap();
    let mut resource = Resource {
        updated: Utc::now(),
        ..Default::default()
    };

    // have to use a `Multipart` struct for this, so loop through it to get what the data
    while let Some(field) = form.next_field().await? {
        let name = field.name().ok_or(AppError::MultipartFormGet)?.to_string();
        match name.as_str() {
            "name" => {
                resource.name = field.text().await?;
            }
            "category" => {
                resource.category = field.text().await?;
            }
            "file" => {
                let new_uuid = Uuid::new_v4();
                let file_name = field
                    .file_name()
                    .ok_or(AppError::MultipartFormGet)?
                    .to_string();
                let file_data = field.bytes().await?;
                let new_file_name = format!("{new_uuid}_{file_name}");
                let write_path = FilePath::new("./assets").join(&new_file_name);
                debug!(
                    "Writing new file to assets dir as part of resource upload: {new_file_name}"
                );
                std::fs::write(write_path, file_data)?;
                resource.file_name = Some(new_file_name);
            }
            "link" => {
                resource.link = Some(field.text().await?);
            }
            _ => {}
        }
    }

    // save the constructed struct fields
    sqlx::query(sql::CREATE_NEW_RESOURCE)
        .bind(&resource.category)
        .bind(&resource.name)
        .bind(resource.file_name)
        .bind(resource.link)
        .bind(resource.updated)
        .execute(&state.db)
        .await?;
    flashed_messages::push_flashed_message(session, MessageLevel::Info, "New resource created")
        .await?;
    let message = format!(
        "{} created a new resource name: {}, category: {}",
        user_info.cid, resource.name, resource.category,
    );
    record_log(message.clone(), &state.db, true).await?;
    post_audit(&state.config, message);
    Ok(Redirect::to("/admin/resources"))
}

/// Edit an existing resource with new information.
///
/// Uploading a new file (or changing a link resource's link) posts a new version
/// of the resource and moves its `updated` date, which means that controllers'
/// initials on it no longer cover it, unless staff tick "Read and initial not
/// needed". Renaming or recategorizing doesn't post a new version.
async fn api_edit_resource(
    State(state): State<Arc<AppState>>,
    session: Session,
    mut form: Multipart,
) -> Result<Redirect, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    if let Some(redirect) =
        reject_if_not_in(&state, &user_info, PermissionsGroup::NamedPosition).await
    {
        return Ok(redirect);
    }
    let user_info = user_info.unwrap();
    let mut id: Option<u32> = None;
    let mut name = String::new();
    let mut category = String::new();
    let mut uploaded_file = None;
    let mut submitted_link = None;
    // checkboxes are only submitted when checked
    let mut initials_not_needed = false;

    // the form always submits both the file and link inputs; empty ones mean "unchanged"
    while let Some(field) = form.next_field().await? {
        let field_name = field.name().ok_or(AppError::MultipartFormGet)?.to_string();
        match field_name.as_str() {
            "id" => id = Some(field.text().await?.parse()?),
            "name" => name = field.text().await?,
            "category" => category = field.text().await?,
            "file" => {
                let file_name = field
                    .file_name()
                    .ok_or(AppError::MultipartFormGet)?
                    .to_string();
                let file_data = field.bytes().await?;
                if !file_data.is_empty() {
                    uploaded_file = Some((file_name, file_data));
                }
            }
            "link" => {
                let link = field.text().await?.trim().to_string();
                if !link.is_empty() {
                    submitted_link = Some(link);
                }
            }
            "initials_not_needed" => initials_not_needed = true,
            _ => {}
        }
    }

    let resource: Option<Resource> = sqlx::query_as(sql::GET_RESOURCE_BY_ID)
        .bind(id)
        .fetch_optional(&state.db)
        .await?;
    let Some(mut resource) = resource else {
        warn!("{} tried to edit unknown resource {id:?}", user_info.cid);
        flashed_messages::push_flashed_message(session, MessageLevel::Error, "Unknown resource")
            .await?;
        return Ok(Redirect::to("/admin/resources"));
    };
    resource.name = name;
    resource.category = category;

    let mut new_version = false;
    if let Some((file_name, file_data)) = uploaded_file {
        let new_file_name = format!("{}_{file_name}", Uuid::new_v4());
        let write_path = FilePath::new("./assets").join(&new_file_name);
        debug!("Writing new file to assets dir as part of resource upload: {new_file_name}");
        std::fs::write(write_path, file_data)?;
        resource.file_name = Some(new_file_name);
        resource.link = None;
        new_version = true;
    } else if resource.file_name.is_none()
        && let Some(link) = submitted_link
        && resource.link.as_ref() != Some(&link)
    {
        resource.link = Some(link);
        new_version = true;
    }
    // the box only matters when posting a new version: it keeps initials on earlier
    // versions counting, while controllers who never initialed it still need to
    let keep_initials = new_version && initials_not_needed;
    if new_version {
        resource.initials_since = if keep_initials {
            Some(resource.initials_required_since())
        } else {
            None
        };
        resource.updated = Utc::now();
    }

    // update the DB record
    sqlx::query(sql::UPDATE_RESOURCE)
        .bind(resource.id)
        .bind(&resource.category)
        .bind(&resource.name)
        .bind(&resource.file_name)
        .bind(&resource.link)
        .bind(resource.updated)
        .bind(resource.initials_since)
        .execute(&state.db)
        .await?;

    // records of opening the document were for the old version; initials are kept
    // as history, and only count if they're newer than the resource's `updated` date
    if new_version {
        sqlx::query(sql::DELETE_SOP_ACCESS_FOR_RESOURCE)
            .bind(resource.id)
            .execute(&state.db)
            .await?;
    }

    // record the update
    let update_message = format!(
        "{} updated resource {} (name: {}, category: {}){}",
        user_info.cid,
        resource.id,
        resource.name,
        resource.category,
        if keep_initials {
            ", posting a new version that doesn't need initialing again"
        } else if new_version {
            ", posting a new version"
        } else {
            ""
        }
    );
    record_log(update_message.clone(), &state.db, true).await?;
    post_audit(&state.config, update_message);
    let needs_initials = state
        .config
        .database
        .category_needs_initials(&resource.category);
    let flash = if new_version && needs_initials && keep_initials {
        "New version posted. Controllers who initialed an earlier version don't need to initial it again."
    } else if new_version && needs_initials {
        "New version posted. Controllers will need to initial it again."
    } else if new_version {
        "New version posted"
    } else {
        "Resource updated"
    };
    flashed_messages::push_flashed_message(session, MessageLevel::Success, flash).await?;

    Ok(Redirect::to("/admin/resources"))
}

/// Page for controllers that are not on the roster but have controller DB entries.
///
/// Any staff members only.
async fn page_off_roster_list(
    State(state): State<Arc<AppState>>,
    session: Session,
) -> Result<Response, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    if let Some(redirect) = reject_if_not_in(&state, &user_info, PermissionsGroup::SomeStaff).await
    {
        return Ok(redirect.into_response());
    }
    let controllers: Vec<Controller> = sqlx::query_as(sql::GET_ALL_CONTROLLERS_OFF_ROSTER)
        .fetch_all(&state.db)
        .await?;
    let flashed_messages = flashed_messages::drain_flashed_messages(session).await?;
    let template = state
        .templates
        .get_template("admin/off_roster_list.jinja")?;
    let rendered = template.render(context! {
       user_info,
       controllers,
       flashed_messages
    })?;
    Ok(Html(rendered).into_response())
}

/// Simple page with controls to render the activity report.
///
/// Admin staff members only.
async fn page_activity_report(
    State(state): State<Arc<AppState>>,
    session: Session,
) -> Result<Response, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    if let Some(redirect) = reject_if_not_in(&state, &user_info, PermissionsGroup::Admin).await {
        return Ok(redirect.into_response());
    }
    let months = sqlx::query(sql::SELECT_ACTIVITY_JUST_MONTHS)
        .fetch_all(&state.db)
        .await?;
    let months: Vec<String> = months
        .iter()
        .map(|row| row.try_get("month").unwrap())
        .sorted()
        .rev()
        .collect();
    let template = state
        .templates
        .get_template("admin/activity_report_container.jinja")?;
    let flashed_messages = flashed_messages::drain_flashed_messages(session).await?;
    let rendered = template.render(context! { user_info, months, flashed_messages })?;
    Ok(Html(rendered).into_response())
}

#[derive(Debug, Deserialize)]
struct ReportParams {
    // none is refused with the message below, not the extractor's 400
    #[serde(default)]
    month: Vec<String>,
}

/// The start of every activity report's cache key; the months follow.
const ACTIVITY_REPORT_CACHE_PREFIX: &str = "ACTIVITY_REPORT:";

/// What an admin sees in place of the report when a month isn't like `2026-10`.
///
/// It is a 200: the page's HTMX shows only 2xx answers.
const ACTIVITY_REPORT_MONTH_REFUSAL: &str = r#"<h2>Activity report</h2>
<div class="alert alert-danger" role="alert">
  Each month must look like 2026-10; nothing was generated.
  <a href="/admin/activity_report" class="alert-link">Back to the activity report</a>
</div>
"#;

/// Whether this is a month like `2026-10`.
fn is_report_month(month: &str) -> bool {
    let bytes = month.as_bytes();
    bytes.len() == 7
        && bytes.iter().enumerate().all(|(i, b)| {
            if i == 4 {
                *b == b'-'
            } else {
                b.is_ascii_digit()
            }
        })
}

/// Page to render the activity report.
///
/// May take up to ~30 seconds to load, so will be loaded into the container page
/// as part of an HTMX action: a POST, as it writes to the audit log and the cache.
/// Cached.
///
/// Admin staff members only.
async fn page_activity_report_generate(
    State(state): State<Arc<AppState>>,
    session: Session,
    months: ExtraForm<ReportParams>,
) -> Result<Response, AppError> {
    #[derive(Serialize)]
    struct BasicInfo {
        cid: u32,
        name: String,
        join_date: Option<DateTime<Utc>>,
        home: bool,
        minutes_online: u32,
    }

    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    if let Some(redirect) = reject_if_not_in(&state, &user_info, PermissionsGroup::Admin).await {
        return Ok(redirect.into_response());
    }
    let user_info = user_info.unwrap();

    let months: Vec<String> = months.0.month.into_iter().sorted().dedup().collect();
    if months.is_empty() || !months.iter().all(|month| is_report_month(month)) {
        return Ok(Html(ACTIVITY_REPORT_MONTH_REFUSAL).into_response());
    }

    // cache this endpoint's returned data for 3 hours, per set of months
    let cache_key = format!("{ACTIVITY_REPORT_CACHE_PREFIX}{}", months.join(","));
    if let Some(cached) = state.cache.get(&cache_key) {
        let elapsed = Instant::now() - cached.inserted;
        if elapsed.as_secs() < 60 * 60 * 3 {
            return Ok(Html(cached.data).into_response());
        }
        state.cache.invalidate(&cache_key);
    }

    record_log(
        format!("{} generating activity report", user_info.cid),
        &state.db,
        true,
    )
    .await?;

    debug!("Getting activity from DB");
    let controllers: Vec<Controller> = sqlx::query_as(sql::GET_ALL_CONTROLLERS_ON_ROSTER)
        .fetch_all(&state.db)
        .await?;
    let activity: Vec<Activity> = sqlx::query_as(sql::GET_ALL_ACTIVITY)
        .fetch_all(&state.db)
        .await?;
    let activity_map: HashMap<u32, u32> =
        activity.iter().fold(HashMap::new(), |mut acc, activity| {
            if !months.contains(&activity.month) {
                return acc;
            }
            acc.entry(activity.cid)
                .and_modify(|entry| *entry += activity.minutes)
                .or_insert(activity.minutes);
            acc
        });
    debug!("Determining violations");
    let rated_violations: Vec<BasicInfo> = controllers
        .iter()
        .filter(|controller| {
            controller.rating > ControllerRating::OBS.as_id()
                && activity_map.get(&controller.cid).unwrap_or(&0) < &180
        })
        .map(|controller| BasicInfo {
            cid: controller.cid,
            name: format!(
                "{} {} ({})",
                controller.first_name,
                controller.last_name,
                match &controller.operating_initials {
                    Some(oi) => oi,
                    None => "??",
                }
            ),
            join_date: controller.join_date,
            home: controller.home_facility == "ZDV",
            minutes_online: *activity_map.get(&controller.cid).unwrap_or(&0),
        })
        .collect();

    debug!("Querying training records for OBS controllers");
    let mut unrated_violations: Vec<BasicInfo> = Vec::new();
    for controller in &controllers {
        if controller.rating != ControllerRating::OBS.as_id() {
            continue;
        }
        let records =
            match vatusa::get_training_records(controller.cid, &state.config.vatsim.vatusa_api_key)
                .await
            {
                Ok(t) => t,
                Err(e) => {
                    error!(
                        "Error getting training record data for {}: {e}",
                        controller.cid
                    );
                    continue;
                }
            };
        let in_time_frame = records
            .iter()
            .filter(|r| {
                let month = &r.session_date[0..7];
                months.contains(&month.to_string())
            })
            .count();
        if in_time_frame == 0 {
            unrated_violations.push(BasicInfo {
                cid: controller.cid,
                name: format!(
                    "{} {} ({})",
                    controller.first_name,
                    controller.last_name,
                    match &controller.operating_initials {
                        Some(oi) => oi,
                        None => "??",
                    }
                ),
                join_date: controller.join_date,
                home: controller.home_facility == "ZDV",
                minutes_online: 0,
            });
        }
    }

    info!("Returning activity report");
    let template = state
        .templates
        .get_template("admin/activity_report.jinja")?;
    let rendered = template.render(context! {
        user_info,
        controllers,
        rated_violations,
        unrated_violations,
        months => months.iter().join(", "),
        now_utc => Utc::now().to_rfc2822(),
    })?;
    state
        .cache
        .insert(cache_key, CacheEntry::new(rendered.clone()));
    Ok(Html(rendered).into_response())
}

/// Clear the existing activity report out of the cache: a POST, from the report's button.
async fn page_activity_report_delete(
    State(state): State<Arc<AppState>>,
    session: Session,
) -> Result<Redirect, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    if let Some(redirect) = reject_if_not_in(&state, &user_info, PermissionsGroup::Admin).await {
        return Ok(redirect);
    }
    for key in state
        .cache
        .iter()
        .map(|entry| entry.key().clone())
        .filter(|key| key.starts_with(ACTIVITY_REPORT_CACHE_PREFIX))
        .collect::<Vec<_>>()
    {
        state.cache.invalidate(&key);
    }
    record_log(
        format!("{} deleted the activity report", user_info.unwrap().cid),
        &state.db,
        true,
    )
    .await?;
    flashed_messages::push_flashed_message(
        session,
        MessageLevel::Success,
        "Activity report deleted",
    )
    .await?;
    Ok(Redirect::to("/admin/activity_report"))
}

/// Remove the specified controllers from the facility.
///
/// Admin members only.
async fn page_activity_report_roster_remove(
    State(state): State<Arc<AppState>>,
    session: Session,
    Json(cids): Json<Vec<u32>>,
) -> Result<Redirect, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    if let Some(redirect) = reject_if_not_in(&state, &user_info, PermissionsGroup::Admin).await {
        return Ok(redirect);
    }
    if cids.is_empty() {
        push_flashed_message(session, MessageLevel::Error, "No controllers selected").await?;
        return Ok(Redirect::to("/admin/activity_report"));
    }
    let user_info = user_info.unwrap();

    for cid in cids {
        if let Err(e) = remove_controller_from_roster(
            cid,
            user_info.cid,
            "POST /admin/activity_report/roster_remove",
            "Did not meet activity requirements per Facility Policy",
            &state.db,
            &state.config,
        )
        .await
        {
            error!("Error removing controller {cid} from roster, activity page: {e}");
        }
    }

    push_flashed_message(session, MessageLevel::Success, "Removals processed").await?;
    Ok(Redirect::to("/admin/activity_report"))
}

/// Page to centrally view all active solo certs.
///
/// All staff members only.
async fn page_solo_cert_list(
    State(state): State<Arc<AppState>>,
    session: Session,
) -> Result<Response, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    if let Some(redirect) = reject_if_not_in(&state, &user_info, PermissionsGroup::SomeStaff).await
    {
        return Ok(redirect.into_response());
    }
    let user_info = user_info.unwrap();
    let solo_certs: Vec<SoloCert> = sqlx::query_as(sql::GET_ALL_SOLO_CERTS)
        .fetch_all(&state.db)
        .await?;
    let cids_and_names = get_controller_cids_and_names(&state.db)
        .await
        .map_err(|err| AppError::GenericFallback("getting cids and names from DB", err))?;
    let flashed_messages = flashed_messages::drain_flashed_messages(session).await?;
    let template = state.templates.get_template("admin/solo_cert_list.jinja")?;
    let rendered = template.render(context! {
        user_info,
        flashed_messages,
        solo_certs,
        cids_and_names
    })?;
    Ok(Html(rendered).into_response())
}

/// Page for listing and adding no-shows for training and events.
///
/// For any staff member.
async fn page_no_show_list(
    State(state): State<Arc<AppState>>,
    session: Session,
) -> Result<Response, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    if let Some(redirect) = reject_if_not_in(&state, &user_info, PermissionsGroup::SomeStaff).await
    {
        return Ok(redirect.into_response());
    }
    let user_info = user_info.unwrap();

    let (filtering, no_shows) = {
        let no_shows: Vec<NoShow> = sqlx::query_as(sql::GET_ALL_NO_SHOW)
            .fetch_all(&state.db)
            .await?;

        if user_info.is_admin || (user_info.is_event_staff && user_info.is_training_staff) {
            ("all", no_shows)
        } else {
            let filter = if user_info.is_event_staff {
                "event"
            } else if user_info.is_training_staff {
                "training"
            } else {
                "none"
            };
            (
                filter,
                no_shows
                    .iter()
                    .filter(|ns| ns.entry_type == filter)
                    .map(|ns| ns.to_owned())
                    .collect(),
            )
        }
    };

    let all_controllers: Vec<Controller> = sqlx::query_as(sql::GET_ALL_CONTROLLERS)
        .fetch_all(&state.db)
        .await?;
    let all_controllers: Vec<(u32, String)> = all_controllers
        .iter()
        .map(|controller| {
            (
                controller.cid,
                format!(
                    "{} {} ({})",
                    controller.first_name,
                    controller.last_name,
                    match controller.operating_initials.as_ref() {
                        Some(oi) => {
                            if oi.is_empty() { "??" } else { oi }
                        }
                        None => "??",
                    }
                ),
            )
        })
        .collect();
    let cid_name_name = get_controller_cids_and_names(&state.db)
        .await
        .map_err(|err| AppError::GenericFallback("getting cids and names from DB", err))?;
    let flashed_messages = flashed_messages::drain_flashed_messages(session).await?;
    let template = state.templates.get_template("admin/no_show_list.jinja")?;
    let rendered = template.render(context! {
        user_info,
        flashed_messages,
        all_controllers,
        cid_name_name,
        filtering,
        no_shows
    })?;
    Ok(Html(rendered).into_response())
}

#[derive(Debug, Deserialize)]
struct NewNoShowForm {
    controller: Option<u32>,
    entry_type: Option<String>,
    notes: Option<String>,
}

/// Submit a new no-show entry.
///
/// For any staff member.
async fn post_new_no_show(
    State(state): State<Arc<AppState>>,
    session: Session,
    Form(new_entry_form): Form<NewNoShowForm>,
) -> Result<Redirect, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    if let Some(redirect) = reject_if_not_in(&state, &user_info, PermissionsGroup::SomeStaff).await
    {
        return Ok(redirect);
    }
    let user_info = user_info.unwrap();

    if new_entry_form.controller.is_none() {
        flashed_messages::push_flashed_message(
            session,
            MessageLevel::Error,
            "Controller not selected",
        )
        .await?;
        return Ok(Redirect::to("/admin/no_show_list"));
    }
    if new_entry_form.entry_type.is_none() {
        flashed_messages::push_flashed_message(session, MessageLevel::Error, "Type not selected")
            .await?;
        return Ok(Redirect::to("/admin/no_show_list"));
    }

    let matching_controller: Option<Controller> = sqlx::query_as(sql::GET_CONTROLLER_BY_CID)
        .bind(new_entry_form.controller)
        .fetch_optional(&state.db)
        .await?;
    if matching_controller.is_none() {
        flashed_messages::push_flashed_message(
            session,
            MessageLevel::Error,
            "No matching controller found",
        )
        .await?;
        return Ok(Redirect::to("/admin/no_show_list"));
    }

    sqlx::query(sql::CREATE_NEW_NO_SHOW_ENTRY)
        .bind(new_entry_form.controller.unwrap())
        .bind(user_info.cid)
        .bind(&new_entry_form.entry_type)
        .bind(Utc::now())
        .bind(&new_entry_form.notes)
        .execute(&state.db)
        .await?;
    flashed_messages::push_flashed_message(session, MessageLevel::Success, "Entry added").await?;
    record_log(
        format!(
            "{} added new no-show entry for {} of {}",
            user_info.cid,
            new_entry_form.controller.unwrap(),
            new_entry_form.entry_type.unwrap()
        ),
        &state.db,
        true,
    )
    .await?;
    Ok(Redirect::to("/admin/no_show_list"))
}

/// API endpoint to delete a no-show entry.
///
/// For any staff member.
async fn api_delete_no_show_entry(
    State(state): State<Arc<AppState>>,
    session: Session,
    Path(id): Path<u32>,
) -> Result<StatusCode, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    if reject_if_not_in(&state, &user_info, PermissionsGroup::SomeStaff)
        .await
        .is_some()
    {
        return Ok(StatusCode::FORBIDDEN);
    }
    let user_info = user_info.unwrap();

    let no_show_entry: Option<NoShow> = sqlx::query_as(sql::GET_NO_SHOW_BY_ID)
        .bind(id)
        .fetch_optional(&state.db)
        .await?;
    let no_show_entry = match no_show_entry {
        Some(e) => e,
        None => {
            flashed_messages::push_flashed_message(
                session,
                MessageLevel::Error,
                "No entry with that ID found",
            )
            .await?;
            warn!(
                "{} tried to delete unknown no-show entry {}",
                user_info.cid, id
            );
            return Ok(StatusCode::NOT_FOUND);
        }
    };
    sqlx::query(sql::DELETE_NO_SHOW_ENTRY)
        .bind(id)
        .execute(&state.db)
        .await?;
    flashed_messages::push_flashed_message(session, MessageLevel::Success, "Entry deleted").await?;
    record_log(
        format!(
            "{} deleted no-show entry #{} for {} of {} from {}",
            user_info.cid,
            id,
            no_show_entry.cid,
            no_show_entry.entry_type,
            no_show_entry.reported_by
        ),
        &state.db,
        true,
    )
    .await?;

    Ok(StatusCode::OK)
}

/// Show a log of important events.
///
/// Admin staff members only.
async fn page_audit_log(
    State(state): State<Arc<AppState>>,
    session: Session,
) -> Result<Response, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    if let Some(redirect) = reject_if_not_in(&state, &user_info, PermissionsGroup::Admin).await {
        return Ok(redirect.into_response());
    }

    let logs: Vec<Log> = sqlx::query_as(sql::GET_ALL_LOGS)
        .fetch_all(&state.db)
        .await?;
    let flashed_messages = flashed_messages::drain_flashed_messages(session).await?;
    let template = state.templates.get_template("admin/audit_log.jinja")?;
    let rendered = template.render(context! {
        user_info,
        flashed_messages,
        logs
    })?;
    Ok(Html(rendered).into_response())
}

/// The most an admin route accepts in a request body, other than the resource uploads.
/// Its forms send a few kilobytes; an email template is the largest.
const ADMIN_BODY_LIMIT: usize = 1024 * 1024;

/// The most a resource upload, new or edited, accepts in a request body: the file and
/// the form's other fields.
const RESOURCE_UPLOAD_LIMIT: usize = 50 * 1024 * 1024;

/// Limit request bodies to `limit` bytes.
///
/// A body declared longer is refused with 413 before anything reads it; one that turns
/// out longer is refused with 413 when reading passes the limit. It also sets axum's
/// own limit, which is 2 MB unless changed, to `limit`.
fn body_limit(limit: usize) -> (DefaultBodyLimit, RequestBodyLimitLayer) {
    (
        DefaultBodyLimit::max(limit),
        RequestBodyLimitLayer::new(limit),
    )
}

/// Middleware that refuses users outside the routes' permissions group before a route
/// reads the request body. Each route still checks its own group as well.
///
/// Pages and forms redirect to the homepage, as their own checks do. The DELETE
/// endpoints, which page scripts call, answer 403, as theirs do.
async fn require_group(
    State((state, group)): State<(Arc<AppState>, PermissionsGroup)>,
    session: Session,
    request: Request,
    next: Next,
) -> Result<Response, AppError> {
    let user_info: Option<UserInfo> = session.get(SESSION_USER_INFO_KEY).await?;
    if let Some(redirect) = reject_if_not_in(&state, &user_info, group).await {
        if request.method() == Method::DELETE {
            return Ok(StatusCode::FORBIDDEN.into_response());
        }
        return Ok(redirect.into_response());
    }
    Ok(next.run(request).await)
}

/// This file's routes and templates.
///
/// The routes are grouped by who may use them. Each group checks its permissions before
/// a route reads the request body, and every route has a body limit.
pub fn router(app_state: &Arc<AppState>) -> Router<Arc<AppState>> {
    let admin = Router::new()
        .route(
            "/admin/feedback",
            get(page_feedback).post(post_feedback_form_handle),
        )
        .route(
            "/admin/feedback/edited",
            post(post_feedback_edited_form_handle),
        )
        .route("/admin/emails", get(page_emails))
        .route("/admin/emails/update", post(post_email_template_update))
        .route("/admin/emails/send", post(post_email_manual_send))
        .route("/admin/logs", get(page_logs))
        .route(
            "/admin/visitor_applications",
            get(page_visitor_applications),
        )
        .route(
            "/admin/visitor_applications/{id}",
            post(post_visitor_application_action),
        )
        .route("/admin/activity_report", get(page_activity_report))
        .route(
            "/admin/activity_report/generate",
            post(page_activity_report_generate),
        )
        .route(
            "/admin/activity_report/delete",
            post(page_activity_report_delete),
        )
        .route(
            "/admin/activity_report/roster_remove",
            post(page_activity_report_roster_remove),
        )
        .route("/admin/audit_log", get(page_audit_log))
        .route_layer(middleware::from_fn_with_state(
            (app_state.clone(), PermissionsGroup::Admin),
            require_group,
        ));

    let named_staff = Router::new()
        .route("/admin/resources", get(page_resources))
        .route("/admin/resources/{id}", delete(api_delete_resource))
        .route_layer(middleware::from_fn_with_state(
            (app_state.clone(), PermissionsGroup::NamedPosition),
            require_group,
        ));

    let some_staff = Router::new()
        .route("/admin/off_roster_list", get(page_off_roster_list))
        .route("/admin/solo_cert_list", get(page_solo_cert_list))
        .route("/admin/resource_initials", get(page_resource_initials))
        .route(
            "/admin/no_show_list",
            get(page_no_show_list).post(post_new_no_show),
        )
        .route("/admin/no_show_list/{id}", delete(api_delete_no_show_entry))
        .route_layer(middleware::from_fn_with_state(
            (app_state.clone(), PermissionsGroup::SomeStaff),
            require_group,
        ));

    // named staff too, with a larger body limit
    let resource_uploads = Router::new()
        .route("/admin/resources", post(post_new_resource))
        .route("/admin/resources/edit", post(api_edit_resource))
        .route_layer(middleware::from_fn_with_state(
            (app_state.clone(), PermissionsGroup::NamedPosition),
            require_group,
        ))
        .layer(body_limit(RESOURCE_UPLOAD_LIMIT));

    admin
        .merge(named_staff)
        .merge(some_staff)
        .layer(body_limit(ADMIN_BODY_LIMIT))
        .merge(resource_uploads)
}

#[cfg(test)]
mod tests {
    //! Requests go through the site's whole router and session layers, on the in-memory
    //! DB of the auth tests. A body records whether anything read it.

    use super::*;
    use crate::endpoints::auth::tests::{SITE, TestApp};
    use crate::endpoints::ids::tests::{capture_logs, logged};
    use axum::{
        body::{Body, Bytes},
        http::{HeaderName, header},
    };
    use std::sync::atomic::{AtomicBool, Ordering};
    use time::OffsetDateTime;
    use tower::ServiceExt;
    use tower_sessions::{
        SessionManagerLayer, SessionStore,
        session::{Id, Record},
    };
    use tower_sessions_sqlx_store::SqliteStore;

    /// Every admin route, with the group that may use it.
    const ROUTES: &[(&str, &str, PermissionsGroup)] = &[
        ("GET", "/admin/feedback", PermissionsGroup::Admin),
        ("POST", "/admin/feedback", PermissionsGroup::Admin),
        ("POST", "/admin/feedback/edited", PermissionsGroup::Admin),
        ("GET", "/admin/emails", PermissionsGroup::Admin),
        ("POST", "/admin/emails/update", PermissionsGroup::Admin),
        ("POST", "/admin/emails/send", PermissionsGroup::Admin),
        ("GET", "/admin/logs", PermissionsGroup::Admin),
        (
            "GET",
            "/admin/visitor_applications",
            PermissionsGroup::Admin,
        ),
        (
            "POST",
            "/admin/visitor_applications/1",
            PermissionsGroup::Admin,
        ),
        ("GET", "/admin/activity_report", PermissionsGroup::Admin),
        (
            "POST",
            "/admin/activity_report/generate",
            PermissionsGroup::Admin,
        ),
        (
            "POST",
            "/admin/activity_report/delete",
            PermissionsGroup::Admin,
        ),
        (
            "POST",
            "/admin/activity_report/roster_remove",
            PermissionsGroup::Admin,
        ),
        ("GET", "/admin/audit_log", PermissionsGroup::Admin),
        ("GET", "/admin/resources", PermissionsGroup::NamedPosition),
        ("POST", "/admin/resources", PermissionsGroup::NamedPosition),
        (
            "POST",
            "/admin/resources/edit",
            PermissionsGroup::NamedPosition,
        ),
        (
            "DELETE",
            "/admin/resources/1",
            PermissionsGroup::NamedPosition,
        ),
        ("GET", "/admin/off_roster_list", PermissionsGroup::SomeStaff),
        ("GET", "/admin/solo_cert_list", PermissionsGroup::SomeStaff),
        (
            "GET",
            "/admin/resource_initials",
            PermissionsGroup::SomeStaff,
        ),
        ("GET", "/admin/no_show_list", PermissionsGroup::SomeStaff),
        ("POST", "/admin/no_show_list", PermissionsGroup::SomeStaff),
        (
            "DELETE",
            "/admin/no_show_list/1",
            PermissionsGroup::SomeStaff,
        ),
    ];

    /// The two routes with the larger limit.
    fn is_upload(path: &str) -> bool {
        path == "/admin/resources" || path == "/admin/resources/edit"
    }

    /// The admin form routes that had no body limit.
    const FORM_ROUTES: [&str; 4] = [
        "/admin/feedback",
        "/admin/feedback/edited",
        "/admin/emails/update",
        "/admin/emails/send",
    ];

    const MB: usize = 1000 * 1000;

    /// The site's router, its session store and its state.
    struct App {
        router: Router,
        store: SqliteStore,
        state: Arc<AppState>,
    }

    /// A user to send requests as: nobody, a controller on the roster with these roles, or
    /// a controller off the roster whose row still has these roles.
    #[derive(Clone, Copy, Debug)]
    enum As {
        Anonymous,
        Roles(u32, &'static str),
        OffRoster(u32, &'static str),
    }

    /// On the roster with no staff role.
    const MEMBER: As = As::Roles(1_000_001, "");
    /// Some staff, but not a named position.
    const MENTOR: As = As::Roles(1_000_002, "MTR");
    /// A named position, but not an admin.
    const FACILITY_ENGINEER: As = As::Roles(1_000_003, "FE");
    /// An admin.
    const AIR_TRAFFIC_MANAGER: As = As::Roles(1_000_004, "ATM");
    /// Taken off the roster, with the ATM role still in their row (vzdv-work#64).
    const FORMER_AIR_TRAFFIC_MANAGER: As = As::OffRoster(1_000_005, "ATM");

    /// A request body of `len` bytes that sets `read` when anything polls it.
    fn watched_body(len: usize, read: &Arc<AtomicBool>) -> Body {
        let read = read.clone();
        Body::from_stream(futures_util::stream::once(async move {
            read.store(true, Ordering::SeqCst);
            Ok::<_, std::io::Error>(Bytes::from(vec![b'a'; len]))
        }))
    }

    /// A multipart form with the fields and one file field, and its content type.
    fn multipart(fields: &[(&str, &str)], file: &[u8]) -> (Vec<u8>, String) {
        let boundary = "vzdv-test-boundary";
        let mut body = Vec::new();
        for (name, value) in fields {
            body.extend_from_slice(
                format!(
                    "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
                )
                .as_bytes(),
            );
        }
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"sop.pdf\"\r\nContent-Type: application/pdf\r\n\r\n"
            )
            .as_bytes(),
        );
        body.extend_from_slice(file);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        (body, format!("multipart/form-data; boundary={boundary}"))
    }

    impl App {
        async fn new() -> Self {
            let state = TestApp::new(false).await.state;
            let store = SqliteStore::new(state.db.clone());
            store.migrate().await.unwrap();
            for user in [
                MEMBER,
                MENTOR,
                FACILITY_ENGINEER,
                AIR_TRAFFIC_MANAGER,
                FORMER_AIR_TRAFFIC_MANAGER,
            ] {
                let (cid, roles, on_roster) = match user {
                    As::Anonymous => continue,
                    As::Roles(cid, roles) => (cid, roles, true),
                    As::OffRoster(cid, roles) => (cid, roles, false),
                };
                // the roster removal clears the home facility
                sqlx::query(
                    "INSERT INTO controller \
                     (cid, first_name, last_name, email, rating, status, home_facility, \
                     is_on_roster, roles) \
                     VALUES ($1, 'Test', 'User', '', 5, 'active', $3, $4, $2)",
                )
                .bind(cid)
                .bind(roles)
                .bind(if on_roster { "ZDV" } else { "" })
                .bind(on_roster)
                .execute(&state.db)
                .await
                .unwrap();
            }
            let router = crate::load_router(SessionManagerLayer::new(store.clone()), &state)
                .with_state(state.clone());
            Self {
                router,
                store,
                state,
            }
        }

        /// The session cookie of a new session signed in as `user`.
        async fn cookie(&self, user: As) -> Option<String> {
            let (As::Roles(cid, _) | As::OffRoster(cid, _)) = user else {
                return None;
            };
            let controller: Option<Controller> = sqlx::query_as(sql::GET_CONTROLLER_BY_CID)
                .bind(cid)
                .fetch_optional(&self.state.db)
                .await
                .unwrap();
            let user_info = UserInfo::new(cid, "Test".to_owned(), "User".to_owned(), &controller);
            let mut record = Record {
                id: Id::default(),
                data: HashMap::from([(
                    SESSION_USER_INFO_KEY.to_owned(),
                    serde_json::to_value(user_info).unwrap(),
                )]),
                expiry_date: OffsetDateTime::now_utc() + time::Duration::hours(1),
            };
            self.store.create(&mut record).await.unwrap();
            Some(format!("id={}", record.id))
        }

        /// Send a request as `user` from one of the site's pages (with its `Origin`), with
        /// a `Content-Length` header if `length` is given.
        async fn send(
            &self,
            method: &str,
            uri: &str,
            user: As,
            content_type: &str,
            length: Option<usize>,
            body: Body,
        ) -> Response {
            let mut request = axum::http::Request::builder()
                .method(method)
                .uri(uri)
                .header(header::ORIGIN, SITE)
                .header(header::CONTENT_TYPE, content_type);
            if let Some(cookie) = self.cookie(user).await {
                request = request.header(header::COOKIE, cookie);
            }
            if let Some(length) = length {
                request = request.header(header::CONTENT_LENGTH, length);
            }
            self.router
                .clone()
                .oneshot(request.body(body).unwrap())
                .await
                .unwrap()
        }

        /// Send a form body with the session cookie and exactly these other headers.
        async fn send_with(
            &self,
            method: &str,
            uri: &str,
            cookie: Option<&str>,
            headers: &[(HeaderName, &str)],
            body: Body,
        ) -> Response {
            let mut request = axum::http::Request::builder().method(method).uri(uri);
            if !headers
                .iter()
                .any(|(name, _)| *name == header::CONTENT_TYPE)
            {
                request = request.header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
            }
            if let Some(cookie) = cookie {
                request = request.header(header::COOKIE, cookie);
            }
            for (name, value) in headers {
                request = request.header(name, *value);
            }
            self.router
                .clone()
                .oneshot(request.body(body).unwrap())
                .await
                .unwrap()
        }

        /// How many rows the DB has written so far. The DB has one connection, which the
        /// site and its session store share, so this counts every write of both.
        async fn db_writes(&self) -> i64 {
            sqlx::query_scalar("SELECT total_changes()")
                .fetch_one(&self.state.db)
                .await
                .unwrap()
        }

        /// A pending visitor application from `cid`.
        async fn add_visitor_request(&self, id: u32, cid: u32) {
            sqlx::query(
                "INSERT INTO visitor_request \
                 (id, cid, first_name, last_name, home_facility, rating, date) \
                 VALUES ($1, $2, 'Visit', 'Or', 'ZAB', 5, $3)",
            )
            .bind(id)
            .bind(cid)
            .bind(Utc::now())
            .execute(&self.state.db)
            .await
            .unwrap();
        }

        async fn count(&self, query: &str) -> i64 {
            sqlx::query_scalar(query)
                .fetch_one(&self.state.db)
                .await
                .unwrap()
        }

        /// Send a body of `len` bytes that records whether it was read; return the
        /// status, where it redirects to, and whether the body was read.
        async fn send_watched(
            &self,
            method: &str,
            uri: &str,
            user: As,
            len: usize,
            declare_length: bool,
        ) -> (StatusCode, Option<String>, bool) {
            let read = Arc::new(AtomicBool::new(false));
            let response = self
                .send(
                    method,
                    uri,
                    user,
                    "application/x-www-form-urlencoded",
                    declare_length.then_some(len),
                    watched_body(len, &read),
                )
                .await;
            let location = response
                .headers()
                .get(header::LOCATION)
                .map(|v| v.to_str().unwrap().to_owned());
            (response.status(), location, read.load(Ordering::SeqCst))
        }
    }

    fn is_in(user: As, group: PermissionsGroup) -> bool {
        match user {
            As::Anonymous => false,
            As::Roles(_, roles) | As::OffRoster(_, roles) => {
                let controller = Controller {
                    roles: roles.to_owned(),
                    is_on_roster: matches!(user, As::Roles(..)),
                    ..Default::default()
                };
                vzdv::controller_can_see(&Some(controller), group)
            }
        }
    }

    /// Form bodies of 10 MB from someone not signed in get 413, and nothing reads them.
    #[tokio::test]
    async fn form_routes_refuse_10_mb_unread() {
        let app = App::new().await;
        for path in FORM_ROUTES {
            let (status, _, read) = app
                .send_watched("POST", path, As::Anonymous, 10 * MB, true)
                .await;
            assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{path}");
            assert!(!read, "{path} read the body");
        }
    }

    /// Every admin route refuses a user outside its group before reading the body, with
    /// the response its own check gives: a redirect home, or 403 for the DELETE endpoints.
    /// The body declares no length, so only the permissions check can stop it.
    #[tokio::test]
    async fn every_route_checks_permissions_before_reading() {
        let app = App::new().await;
        for &(method, path, group) in ROUTES {
            for user in [As::Anonymous, MEMBER, MENTOR, FACILITY_ENGINEER] {
                if is_in(user, group) {
                    continue;
                }
                let (status, location, read) =
                    app.send_watched(method, path, user, 1000, false).await;
                if method == "DELETE" {
                    assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path} as {user:?}");
                } else {
                    assert_eq!(status, StatusCode::SEE_OTHER, "{method} {path} as {user:?}");
                    assert_eq!(
                        location.as_deref(),
                        Some("/"),
                        "{method} {path} as {user:?}"
                    );
                }
                assert!(!read, "{method} {path} as {user:?} read the body");
            }
        }
    }

    /// vzdv-work#64 AC2: a controller taken off the roster whose row still has ATM is sent
    /// home from the admin feedback page; an ATM on the roster still opens it.
    #[tokio::test]
    async fn former_staff_are_refused_admin_pages() {
        let app = App::new().await;
        let get = |user| {
            app.send(
                "GET",
                "/admin/feedback",
                user,
                "text/plain",
                None,
                Body::empty(),
            )
        };

        let response = get(FORMER_AIR_TRAFFIC_MANAGER).await;
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert_eq!(response.headers().get(header::LOCATION).unwrap(), "/");

        let response = get(AIR_TRAFFIC_MANAGER).await;
        assert_eq!(response.status(), StatusCode::OK);
    }

    /// vzdv-work#64: that controller is refused on every admin route, as anyone outside the
    /// route's group is, before anything reads the body.
    #[tokio::test]
    async fn former_staff_are_refused_on_every_admin_route() {
        let app = App::new().await;
        for &(method, path, _) in ROUTES {
            let (status, location, read) = app
                .send_watched(method, path, FORMER_AIR_TRAFFIC_MANAGER, 1000, false)
                .await;
            if method == "DELETE" {
                assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path}");
            } else {
                assert_eq!(status, StatusCode::SEE_OTHER, "{method} {path}");
                assert_eq!(location.as_deref(), Some("/"), "{method} {path}");
            }
            assert!(!read, "{method} {path} read the body");
        }
    }

    /// Every admin route refuses a body declared over its limit with 413 before reading
    /// it, whoever sends it: 1 MiB, or 50 MiB for the resource uploads.
    #[tokio::test]
    async fn every_route_has_a_body_limit() {
        let app = App::new().await;
        for &(method, path, _) in ROUTES {
            let limit = if is_upload(path) && method == "POST" {
                RESOURCE_UPLOAD_LIMIT
            } else {
                ADMIN_BODY_LIMIT
            };
            for user in [As::Anonymous, AIR_TRAFFIC_MANAGER] {
                let (status, _, read) = app.send_watched(method, path, user, limit + 1, true).await;
                assert_eq!(
                    status,
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "{method} {path} as {user:?}"
                );
                assert!(!read, "{method} {path} as {user:?} read the body");
            }
        }
    }

    /// An admin's form still works, and one that turns out longer than the limit without
    /// declaring it is refused once reading passes the limit.
    #[tokio::test]
    async fn admin_forms_work_within_the_limit() {
        let app = App::new().await;
        let name = email::templates::VISITOR_ACCEPTED;
        sqlx::query("INSERT INTO email_template (name, subject, body) VALUES ($1, 'old', 'old')")
            .bind(name)
            .execute(&app.state.db)
            .await
            .unwrap();
        let template_body = "a".repeat(512 * 1024);
        let form = format!("name={name}&subject=new&body={template_body}");
        let response = app
            .send(
                "POST",
                "/admin/emails/update",
                AIR_TRAFFIC_MANAGER,
                "application/x-www-form-urlencoded",
                Some(form.len()),
                Body::from(form),
            )
            .await;
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert_eq!(
            response.headers().get(header::LOCATION).unwrap(),
            "/admin/emails"
        );
        let stored: String = sqlx::query_scalar("SELECT body FROM email_template WHERE name=$1")
            .bind(name)
            .fetch_one(&app.state.db)
            .await
            .unwrap();
        assert_eq!(stored, template_body);

        let (status, _, read) = app
            .send_watched(
                "POST",
                "/admin/emails/update",
                AIR_TRAFFIC_MANAGER,
                ADMIN_BODY_LIMIT + 1,
                false,
            )
            .await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
        assert!(read);

        // a page still opens for staff in its group
        let response = app
            .send(
                "GET",
                "/admin/off_roster_list",
                MENTOR,
                "text/plain",
                None,
                Body::empty(),
            )
            .await;
        assert_eq!(response.status(), StatusCode::OK);
    }

    /// A named staff member uploads a 20 MB resource file, new and as a new version,
    /// and it is stored as before.
    #[tokio::test]
    async fn named_staff_upload_20_mb_resources() {
        let app = App::new().await;
        // tests run in the crate's directory; the site writes uploads to `./assets`
        std::fs::create_dir_all("assets").unwrap();
        let file: Vec<u8> = (0..20 * MB).map(|i| (i % 251) as u8).collect();
        let stored_file = |id: u32| {
            let db = app.state.db.clone();
            async move {
                let resource: Resource = sqlx::query_as(sql::GET_RESOURCE_BY_ID)
                    .bind(id)
                    .fetch_one(&db)
                    .await
                    .unwrap();
                let path = FilePath::new("assets").join(resource.file_name.unwrap());
                let data = std::fs::read(&path).unwrap();
                std::fs::remove_file(&path).unwrap();
                data
            }
        };

        let (body, content_type) = multipart(&[("name", "SOP"), ("category", "SOPs")], &file);
        let response = app
            .send(
                "POST",
                "/admin/resources",
                FACILITY_ENGINEER,
                &content_type,
                Some(body.len()),
                Body::from(body),
            )
            .await;
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert_eq!(
            response.headers().get(header::LOCATION).unwrap(),
            "/admin/resources"
        );
        let id: u32 = sqlx::query_scalar("SELECT id FROM resource WHERE name='SOP'")
            .fetch_one(&app.state.db)
            .await
            .unwrap();
        assert!(stored_file(id).await == file, "new resource's file differs");

        let new_version: Vec<u8> = file.iter().rev().copied().collect();
        let (body, content_type) = multipart(
            &[
                ("id", &id.to_string()),
                ("name", "SOP"),
                ("category", "SOPs"),
            ],
            &new_version,
        );
        let response = app
            .send(
                "POST",
                "/admin/resources/edit",
                FACILITY_ENGINEER,
                &content_type,
                Some(body.len()),
                Body::from(body),
            )
            .await;
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert!(
            stored_file(id).await == new_version,
            "new version's file differs"
        );
    }

    /// Every route of the site that can change something, and the method it takes.
    const SITE_WRITES: &[(&str, &str)] = &[
        ("POST", "/feedback"),
        ("POST", "/auth/logout"),
        ("POST", "/admin/feedback"),
        ("POST", "/admin/feedback/edited"),
        ("POST", "/admin/emails/update"),
        ("POST", "/admin/emails/send"),
        ("POST", "/admin/visitor_applications/1"),
        ("POST", "/admin/activity_report/generate"),
        ("POST", "/admin/activity_report/delete"),
        ("POST", "/admin/activity_report/roster_remove"),
        ("POST", "/admin/resources"),
        ("POST", "/admin/resources/edit"),
        ("DELETE", "/admin/resources/1"),
        ("POST", "/admin/no_show_list"),
        ("DELETE", "/admin/no_show_list/1"),
        ("POST", "/airspace/staffing_request"),
        ("POST", "/airspace/splits/save"),
        ("POST", "/airspace/splits/delete"),
        ("POST", "/facility/resources"),
        ("POST", "/facility/visitor_application/form"),
        ("POST", "/controller/1000001/discord/unlink"),
        ("POST", "/controller/1000001/ois"),
        ("POST", "/controller/1000001/certs"),
        ("POST", "/controller/1000001/loa"),
        ("POST", "/controller/1000001/certs/solo"),
        ("DELETE", "/controller/1000001/certs/solo/1"),
        ("POST", "/controller/1000001/certs/solo/edit"),
        ("POST", "/controller/1000001/note"),
        ("DELETE", "/controller/1000001/note/1"),
        ("POST", "/controller/1000001/training_records"),
        ("POST", "/controller/1000001/roles"),
        ("POST", "/controller/1000001/remove"),
        ("POST", "/controller/1000001/vatusa_sync"),
        ("POST", "/events"),
        ("POST", "/events/1"),
        ("DELETE", "/events/1"),
        ("POST", "/events/1/register"),
        ("POST", "/events/1/unregister"),
        ("POST", "/events/1/add_position"),
        ("POST", "/events/1/delete_position/1"),
        ("POST", "/events/1/set_position"),
        ("POST", "/events/1/set_cic_position"),
        ("POST", "/events/1/add_cic_position"),
        ("POST", "/events/1/delete_cic_position/1"),
        ("POST", "/events/1/no_show"),
        ("POST", "/events/1/assign_enroute_sector_split"),
        ("POST", "/events/1/remove_enroute_sector_split"),
        ("POST", "/ids/vatis/submit"),
    ];

    /// #62 AC1: a link that would accept a visitor application, followed by an admin, gets
    /// 405 and changes nothing. So do the other links that changed something.
    #[tokio::test]
    async fn state_changes_refuse_get() {
        let app = App::new().await;
        app.add_visitor_request(1, 1_000_099).await;
        let cookie = app.cookie(AIR_TRAFFIC_MANAGER).await.unwrap();
        for path in [
            "/admin/visitor_applications/1?action=accept",
            "/admin/visitor_applications/1?action=deny",
            "/admin/activity_report/generate?month=2026-11",
            "/admin/activity_report/delete",
            "/auth/logout",
        ] {
            // a link from another site: no Origin
            let response = app
                .send_with("GET", path, Some(&cookie), &[], Body::empty())
                .await;
            assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED, "{path}");
        }
        assert_eq!(app.count("SELECT COUNT(*) FROM visitor_request").await, 1);
        assert_eq!(
            app.count("SELECT COUNT(*) FROM controller WHERE cid = 1000099")
                .await,
            0
        );
        assert_eq!(app.count("SELECT COUNT(*) FROM log").await, 0);
        // still signed in
        let response = app
            .send_with("GET", "/admin/audit_log", Some(&cookie), &[], Body::empty())
            .await;
        assert_eq!(response.status(), StatusCode::OK);
    }

    /// #62 AC2: a request from another site to any route that can change something gets
    /// 403 with an admin's valid session, before anything reads its body or writes the DB.
    #[tokio::test]
    async fn writes_from_another_site_are_refused() {
        let app = App::new().await;
        app.add_visitor_request(1, 1_000_099).await;
        let cookie = app.cookie(AIR_TRAFFIC_MANAGER).await.unwrap();
        let other_sites: [&[(HeaderName, &str)]; 6] = [
            &[(header::ORIGIN, "https://evil.example")],
            // the training site, which SameSite=Lax counts as the same site
            &[(header::ORIGIN, "https://training.zdvartcc.org")],
            &[(header::ORIGIN, "null")],
            &[
                (header::ORIGIN, "https://evil.example"),
                (
                    header::REFERER,
                    "http://localhost:3000/admin/visitor_applications",
                ),
            ],
            &[(header::REFERER, "https://evil.example/page")],
            // neither header, with a session cookie
            &[],
        ];
        for &(method, path) in SITE_WRITES {
            for headers in other_sites {
                let before = app.db_writes().await;
                let read = Arc::new(AtomicBool::new(false));
                let response = app
                    .send_with(
                        method,
                        path,
                        Some(&cookie),
                        headers,
                        watched_body(100, &read),
                    )
                    .await;
                assert_eq!(
                    response.status(),
                    StatusCode::FORBIDDEN,
                    "{method} {path} {headers:?}"
                );
                assert!(
                    !read.load(Ordering::SeqCst),
                    "{method} {path} {headers:?} read the body"
                );
                assert_eq!(
                    app.db_writes().await,
                    before,
                    "{method} {path} {headers:?} wrote"
                );
            }
        }
        assert_eq!(app.count("SELECT COUNT(*) FROM visitor_request").await, 1);
    }

    /// #62 AC3: the site's own forms still work, sent with its `Origin` or, without one, its
    /// `Referer`; and a client that isn't a browser, with neither header and no session
    /// cookie, still reaches the vATIS endpoint.
    #[tokio::test]
    async fn site_forms_still_work() {
        let app = App::new().await;
        let response = app
            .send(
                "POST",
                "/admin/activity_report/generate",
                AIR_TRAFFIC_MANAGER,
                "application/x-www-form-urlencoded",
                None,
                Body::from("month=2026-10&month=2026-11&month=2026-12"),
            )
            .await;
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let body = String::from_utf8_lossy(&body);
        assert!(body.contains("Rated controller violations"), "{body}");
        assert!(body.contains("2026-11"), "{body}");
        assert!(
            body.contains(r#"action="/admin/activity_report/delete""#),
            "{body}"
        );

        let cookie = app.cookie(AIR_TRAFFIC_MANAGER).await.unwrap();
        let from_report = [(
            header::REFERER,
            "http://localhost:3000/admin/activity_report",
        )];
        let response = app
            .send_with(
                "POST",
                "/admin/activity_report/delete",
                Some(&cookie),
                &from_report,
                Body::empty(),
            )
            .await;
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert_eq!(
            response.headers().get(header::LOCATION).unwrap(),
            "/admin/activity_report"
        );
        assert_eq!(
            app.count("SELECT COUNT(*) FROM log WHERE message LIKE '%deleted the activity report'")
                .await,
            1
        );

        let response = app
            .send_with(
                "POST",
                "/ids/vatis/submit",
                None,
                &[(header::CONTENT_TYPE, "application/json")],
                Body::from("{}"),
            )
            .await;
        assert_ne!(response.status(), StatusCode::FORBIDDEN);
        assert!(response.status().is_client_error(), "{}", response.status());
    }

    /// #62: only `accept` and `deny` are actions on a visitor application. Anything else is
    /// refused before the handler, so it never reaches the audit log or VATUSA.
    #[tokio::test]
    async fn visitor_application_action_is_accept_or_deny() {
        let app = App::new().await;
        app.add_visitor_request(1, 1_000_099).await;
        for form in [
            "action=approve",
            "action=ACCEPT",
            "action=accept%3Cimg%20src%3Dx%3E",
            "action=",
            "",
        ] {
            let response = app
                .send(
                    "POST",
                    "/admin/visitor_applications/1",
                    AIR_TRAFFIC_MANAGER,
                    "application/x-www-form-urlencoded",
                    None,
                    Body::from(form),
                )
                .await;
            assert_eq!(
                response.status(),
                StatusCode::UNPROCESSABLE_ENTITY,
                "{form:?}"
            );
        }
        assert_eq!(app.count("SELECT COUNT(*) FROM visitor_request").await, 1);
        assert_eq!(app.count("SELECT COUNT(*) FROM log").await, 0);
        for action in [
            VisitorApplicationAction::Accept,
            VisitorApplicationAction::Deny,
        ] {
            let parsed: VisitorApplicationAction =
                serde_json::from_value(serde_json::json!(action.as_str())).unwrap();
            assert_eq!(parsed, action);
        }
    }

    /// What an admin is told when a month is not like `2026-10`.
    const MONTH_REFUSAL: &str = "Each month must look like 2026-10; nothing was generated.";

    impl App {
        /// Ask for the activity report with this form body as an admin, as the page's
        /// htmx form posts it (#62).
        async fn activity_report(&self, query: &str) -> (StatusCode, String) {
            let response = self
                .send(
                    "POST",
                    "/admin/activity_report/generate",
                    AIR_TRAFFIC_MANAGER,
                    "application/x-www-form-urlencoded",
                    None,
                    Body::from(query.to_owned()),
                )
                .await;
            let status = response.status();
            let body = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            (status, String::from_utf8_lossy(&body).into_owned())
        }

        /// The activity report keys in the cache, sorted.
        fn report_keys(&self) -> Vec<String> {
            self.state
                .cache
                .iter()
                .map(|entry| entry.key().clone())
                .filter(|key| key.starts_with("ACTIVITY_REPORT"))
                .sorted()
                .collect()
        }

        /// How many times a report was generated, by the log.
        async fn reports_generated(&self) -> i64 {
            sqlx::query_scalar(
                "SELECT COUNT(*) FROM log WHERE message LIKE '%generating activity report'",
            )
            .fetch_one(&self.state.db)
            .await
            .unwrap()
        }
    }

    /// A month that isn't like `2026-10`, or none, is refused with a message the page
    /// shows, without the value; nothing is generated, logged or cached.
    #[tokio::test]
    async fn activity_report_refuses_months_not_like_2026_10() {
        let app = App::new().await;
        for query in [
            "month=%3Cimg%20src%3Dx%3E",
            "month=2026-10&month=%3Cimg%20src%3Dx%3E",
            "month=2026-1",
            "month=2026-100",
            "month=",
            "",
        ] {
            let (status, body) = app.activity_report(query).await;
            assert_eq!(status, StatusCode::OK, "{query}");
            assert!(body.contains(MONTH_REFUSAL), "{query}: {body}");
            assert!(!body.contains("img"), "{query}: the month is in the answer");
            assert!(!body.contains("Months:"), "{query}: a report was shown");
        }
        assert_eq!(app.report_keys(), Vec::<String>::new());
        assert_eq!(app.reports_generated().await, 0);
    }

    /// After a refused month, a report for 2026-10 is for 2026-10.
    #[tokio::test]
    async fn activity_report_after_a_refused_month_is_for_the_month_asked() {
        let app = App::new().await;
        app.activity_report("month=%3Cimg%20src%3Dx%3E").await;
        let (status, body) = app.activity_report("month=2026-10").await;
        assert_eq!(status, StatusCode::OK);
        assert!(body.contains("<p>Months: 2026-10 </p>"), "{body}");
        assert!(!body.contains("img"), "the refused month is in the report");
    }

    /// Each set of months has its own cached report, whatever their order or repeats.
    #[tokio::test]
    async fn activity_report_is_cached_per_months() {
        let app = App::new().await;
        let (_, body) = app.activity_report("month=2026-09").await;
        assert!(body.contains("<p>Months: 2026-09 </p>"), "{body}");
        let (_, body) = app.activity_report("month=2026-10").await;
        assert!(body.contains("<p>Months: 2026-10 </p>"), "{body}");
        assert!(!body.contains("2026-09"), "served the 2026-09 report");

        for query in [
            "month=2026-10&month=2026-09&month=2026-10",
            "month=2026-09&month=2026-10",
        ] {
            let (_, body) = app.activity_report(query).await;
            assert!(body.contains("<p>Months: 2026-09, 2026-10 </p>"), "{query}");
        }
        assert_eq!(
            app.report_keys(),
            [
                "ACTIVITY_REPORT:2026-09",
                "ACTIVITY_REPORT:2026-09,2026-10",
                "ACTIVITY_REPORT:2026-10",
            ]
        );
        assert_eq!(app.reports_generated().await, 3);
    }

    /// Deleting the activity report drops every cached report and nothing else.
    #[tokio::test]
    async fn activity_report_delete_clears_every_report() {
        let app = App::new().await;
        app.activity_report("month=2026-09").await;
        app.activity_report("month=2026-10").await;
        app.state
            .cache
            .insert("OTHER".to_owned(), CacheEntry::new("other".to_owned()));
        assert_eq!(
            app.report_keys(),
            ["ACTIVITY_REPORT:2026-09", "ACTIVITY_REPORT:2026-10"]
        );

        let response = app
            .send(
                "POST",
                "/admin/activity_report/delete",
                AIR_TRAFFIC_MANAGER,
                "text/plain",
                None,
                Body::empty(),
            )
            .await;
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert_eq!(
            response.headers().get(header::LOCATION).unwrap(),
            "/admin/activity_report"
        );
        assert_eq!(app.report_keys(), Vec::<String>::new());
        assert!(app.state.cache.contains_key(&"OTHER".to_owned()));
    }

    /// The one log line about changes to `cid`'s record that mentions `needle`.
    fn change_line(cid: u32, needle: &str) -> String {
        let lines: Vec<_> = logged(&format!("Roster change: {cid} "))
            .into_iter()
            .filter(|line| line.contains(needle))
            .collect();
        assert_eq!(lines.len(), 1, "{needle}: {lines:?}");
        assert!(!lines[0].contains("Secret"), "no names: {lines:?}");
        assert!(!lines[0].contains('@'), "no emails: {lines:?}");
        lines[0].clone()
    }

    /// A home controller on the roster, for the tests about log lines.
    async fn add_home_controller(app: &App, cid: u32) {
        sqlx::query(
            "INSERT INTO controller \
             (cid, first_name, last_name, email, rating, status, home_facility, is_on_roster, \
             roles, operating_initials, discord_id) \
             VALUES ($1, 'Secretfirst', 'Secretlast', 'secret@example.com', 4, 'active', 'ZDV', \
             TRUE, 'MTR', 'AB', '123456789')",
        )
        .bind(cid)
        .execute(&app.state.db)
        .await
        .unwrap();
    }

    /// vzdv-work#117 AC5: what staff change on a controller's page is logged with who did
    /// it, for whom, through which route, and what is different.
    #[tokio::test]
    async fn staff_changes_to_a_controller_are_logged() {
        capture_logs();
        let app = App::new().await;
        const CID: u32 = 8_100_001;
        add_home_controller(&app, CID).await;
        let post = async |page: &str, form: &'static str| {
            let response = app
                .send(
                    "POST",
                    &format!("/controller/{CID}/{page}"),
                    AIR_TRAFFIC_MANAGER,
                    "application/x-www-form-urlencoded",
                    None,
                    Body::from(form),
                )
                .await;
            assert_eq!(response.status(), StatusCode::SEE_OTHER, "{page}");
        };

        post("roles", "MTR=on&WM=on").await;
        post("ois", "initials=cd").await;
        post("certs", "GC+T1=training").await;
        post("certs", "GC+T1=certified").await;
        post("loa", "loa=2027-01-31T00%3A00").await;
        post("discord/unlink", "").await;
        // the same again changes nothing and logs nothing
        post("ois", "initials=").await;
        post("ois", "initials=").await;

        let by = "changed by staff 1000004 with POST /controller/{cid}";
        for (route, what) in [
            ("roles", "roles added WM."),
            ("ois", "initials AB -> CD."),
            ("ois", "initials CD -> none."),
            ("certs", "added 1 certification (GC T1 training)."),
            ("certs", "certification GC T1 training -> certified."),
            ("loa", "LOA until none -> 2027-01-31."),
            ("discord/unlink", "Discord account unlinked."),
        ] {
            let line = change_line(CID, what);
            assert!(
                line.ends_with(&format!("Roster change: {CID} {by}/{route}. {what}")),
                "{line}"
            );
        }
        assert_eq!(logged(&format!("Roster change: {CID} changed")).len(), 7);
    }

    /// vzdv-work#117 AC5: a removal by staff. The two routes call VATUSA before the DB, so
    /// this makes the same DB change the way `remove_controller_from_roster` logs it.
    #[tokio::test]
    async fn a_removal_by_staff_is_logged() {
        capture_logs();
        let app = App::new().await;
        const CID: u32 = 8_100_002;
        add_home_controller(&app, CID).await;

        let route = "POST /controller/{cid}/remove";
        let mut change = StaffChange::start(&app.state.db, 1_000_004, CID, route).await;
        change.log_vatusa_accepted("removed from the home roster");
        sqlx::query(sql::UPDATE_REMOVED_FROM_ROSTER)
            .bind(CID)
            .execute(&app.state.db)
            .await
            .unwrap();
        change.log().await;

        let line = change_line(CID, "at VATUSA");
        assert!(
            line.ends_with(
                "8100002 removed from the home roster at VATUSA by staff 1000004 with POST \
                 /controller/{cid}/remove."
            ),
            "{line}"
        );
        let line = change_line(CID, "Before:");
        assert!(
            line.contains(
                "8100002 removed by staff 1000004 with POST /controller/{cid}/remove. Before: on \
                 the roster, home, rating S3, "
            ),
            "{line}"
        );
        let cleared = line.split("Cleared: ").nth(1).unwrap();
        assert!(cleared.contains("initials AB"), "{line}");
    }
}
