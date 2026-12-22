//! Shared JSON-RPC 2.0 data-method dispatcher used by the GUI, headless daemon, and offline CLI.

use std::path::Path;

use chrono::{DateTime, Duration, NaiveDate, Utc};
use chrono_tz::Tz;
use serde_json::{Value, json};

use super::super::{
    AccountsRegistry, CalendarCollection, CalendarColor, CalendarId, DateWindow, EventOccurrence,
    EventStatus, EventUid, OccurrenceSpan, PaletteRole, QuickAddContext, QuickAddPreview, Reminder,
    ReminderConfig, ReminderScheduler, ReminderStateStore, StatusBarSnapshot, StoreError,
    VdirRepository,
};
use super::{
    ERR_INTERNAL, ERR_INVALID_PARAMS, IpcAccountSummary, IpcEventSummary, IpcReminderSummary,
    RpcRequest, RpcResponse,
};

const DEFAULT_LIST_DAYS: u32 = 7;
const MAX_LIST_DAYS: u32 = 3660;
const DEFAULT_NEXT_LIMIT: usize = 5;
const MAX_NEXT_LIMIT: usize = 100;
const NEXT_HORIZON_DAYS: u64 = 30;

/// Filesystem and clock context for [`handle_data_rpc`].
pub struct DataRpcContext<'a> {
    pub vdir_root: &'a Path,
    pub accounts_path: Option<&'a Path>,
    pub reminder_state_path: &'a Path,
    pub display_tz: Tz,
    pub now: DateTime<Utc>,
}

/// Dispatches the six UI-free data/query/mutation RPC methods, returning `None` for window, view,
/// date, or sync methods handled by the host process.
#[must_use]
pub fn handle_data_rpc(req: &RpcRequest, ctx: &DataRpcContext<'_>) -> Option<RpcResponse> {
    match req.method.as_str() {
        "events.list" => Some(handle_events_list(req, ctx)),
        "events.next" => Some(handle_events_next(req, ctx)),
        "events.quick_add" => Some(handle_events_quick_add(req, ctx)),
        "reminders.list" => Some(handle_reminders_list(req, ctx)),
        "accounts.list" => Some(handle_accounts_list(req, ctx)),
        "status.get" => Some(handle_status_get(req, ctx)),
        _ => None,
    }
}

/// Converts an expanded [`EventOccurrence`] into an IPC summary DTO in `zone`.
#[must_use]
pub fn occurrence_to_ipc_summary(occ: &EventOccurrence, zone: Tz) -> IpcEventSummary {
    let (start, end, all_day) = match occ.span {
        OccurrenceSpan::AllDay {
            start,
            end_exclusive,
        } => (
            start.format("%Y-%m-%d").to_string(),
            end_exclusive.format("%Y-%m-%d").to_string(),
            true,
        ),
        OccurrenceSpan::Timed { start, end } => (
            start.with_timezone(&zone).to_rfc3339(),
            end.with_timezone(&zone).to_rfc3339(),
            false,
        ),
    };
    IpcEventSummary {
        uid: occ.event.uid.as_str().to_owned(),
        calendar_id: occ.event.calendar_id.as_str().to_owned(),
        summary: occ.event.summary.clone(),
        start,
        end,
        all_day,
        location: occ.event.location.clone(),
        conference_url: occ.event.conference_url.clone(),
    }
}

/// Converts a [`Reminder`] into an IPC summary DTO.
#[must_use]
pub fn reminder_to_ipc_summary(rem: &Reminder) -> IpcReminderSummary {
    IpcReminderSummary {
        notification_id: rem.key.notification_id(),
        uid: rem.key.uid.as_str().to_owned(),
        summary: rem.occurrence.event.summary.clone(),
        fire_at: rem.fire_at.to_rfc3339(),
    }
}

fn params_object(params: &Value) -> Result<Option<&serde_json::Map<String, Value>>, RpcResponse> {
    match params {
        Value::Null => Ok(None),
        Value::Object(map) => Ok(Some(map)),
        _ => Err(RpcResponse::err(
            Value::Null,
            ERR_INVALID_PARAMS,
            "params must be a JSON object",
        )),
    }
}

fn parse_optional_date(
    map: Option<&serde_json::Map<String, Value>>,
    field: &str,
    id: &Value,
) -> Result<Option<NaiveDate>, RpcResponse> {
    let Some(value) = map.and_then(|m| m.get(field)) else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    let Some(raw) = value.as_str() else {
        return Err(RpcResponse::err(
            id.clone(),
            ERR_INVALID_PARAMS,
            format!("{field} must be a YYYY-MM-DD string"),
        ));
    };
    NaiveDate::parse_from_str(raw.trim(), "%Y-%m-%d")
        .map(Some)
        .map_err(|_| {
            RpcResponse::err(
                id.clone(),
                ERR_INVALID_PARAMS,
                format!("invalid date for {field}: expected YYYY-MM-DD"),
            )
        })
}

fn parse_optional_u64(
    map: Option<&serde_json::Map<String, Value>>,
    field: &str,
    id: &Value,
) -> Result<Option<u64>, RpcResponse> {
    let Some(value) = map.and_then(|m| m.get(field)) else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    value.as_u64().map(Some).ok_or_else(|| {
        RpcResponse::err(
            id.clone(),
            ERR_INVALID_PARAMS,
            format!("{field} must be a non-negative integer"),
        )
    })
}

fn handle_events_list(req: &RpcRequest, ctx: &DataRpcContext<'_>) -> RpcResponse {
    let map = match params_object(&req.params) {
        Ok(m) => m,
        Err(mut err) => {
            err.id = req.id.clone();
            return err;
        }
    };
    let today = ctx.now.with_timezone(&ctx.display_tz).date_naive();
    let from = match parse_optional_date(map, "from", &req.id) {
        Ok(Some(date)) => date,
        Ok(None) => today,
        Err(err) => return err,
    };
    let to = match parse_optional_date(map, "to", &req.id) {
        Ok(val) => val,
        Err(err) => return err,
    };
    let days = match parse_optional_u64(map, "days", &req.id) {
        Ok(Some(val)) => {
            u32::try_from(val.clamp(1, u64::from(MAX_LIST_DAYS))).unwrap_or(MAX_LIST_DAYS)
        }
        Ok(None) => DEFAULT_LIST_DAYS,
        Err(err) => return err,
    };

    let window = if let Some(end_day) = to {
        if end_day < from {
            return RpcResponse::err(
                req.id.clone(),
                ERR_INVALID_PARAMS,
                "to date must not precede from date",
            );
        }
        DateWindow::new(from, end_day.succ_opt().unwrap_or(end_day))
    } else {
        DateWindow::days_from(from, u64::from(days))
    };

    let loaded = match VdirRepository::new(ctx.vdir_root.to_path_buf()).load() {
        Ok(loaded) => loaded,
        Err(err) => {
            return RpcResponse::err(
                req.id.clone(),
                ERR_INTERNAL,
                format!("failed to load vdir: {err}"),
            );
        }
    };
    let events: Vec<IpcEventSummary> = loaded
        .store
        .occurrences(window, ctx.display_tz)
        .iter()
        .map(|occ| occurrence_to_ipc_summary(occ, ctx.display_tz))
        .collect();
    RpcResponse::ok(req.id.clone(), json!({ "events": events }))
}

fn handle_events_next(req: &RpcRequest, ctx: &DataRpcContext<'_>) -> RpcResponse {
    let map = match params_object(&req.params) {
        Ok(m) => m,
        Err(mut err) => {
            err.id = req.id.clone();
            return err;
        }
    };
    let limit = match parse_optional_u64(map, "limit", &req.id) {
        Ok(Some(val)) => {
            usize::try_from(val.clamp(1, MAX_NEXT_LIMIT as u64)).unwrap_or(MAX_NEXT_LIMIT)
        }
        Ok(None) => DEFAULT_NEXT_LIMIT,
        Err(err) => return err,
    };
    let today = ctx.now.with_timezone(&ctx.display_tz).date_naive();
    let window = DateWindow::days_from(today, NEXT_HORIZON_DAYS);
    let loaded = match VdirRepository::new(ctx.vdir_root.to_path_buf()).load() {
        Ok(loaded) => loaded,
        Err(err) => {
            return RpcResponse::err(
                req.id.clone(),
                ERR_INTERNAL,
                format!("failed to load vdir: {err}"),
            );
        }
    };
    let events: Vec<IpcEventSummary> = loaded
        .store
        .occurrences(window, ctx.display_tz)
        .into_iter()
        .filter(|occ| {
            occ.event.status != EventStatus::Cancelled && occ.span.end_utc(ctx.display_tz) > ctx.now
        })
        .take(limit)
        .map(|occ| occurrence_to_ipc_summary(&occ, ctx.display_tz))
        .collect();
    RpcResponse::ok(req.id.clone(), json!({ "events": events }))
}

fn handle_events_quick_add(req: &RpcRequest, ctx: &DataRpcContext<'_>) -> RpcResponse {
    let map = match params_object(&req.params) {
        Ok(Some(m)) => m,
        Ok(None) => {
            return RpcResponse::err(
                req.id.clone(),
                ERR_INVALID_PARAMS,
                "text parameter is required",
            );
        }
        Err(mut err) => {
            err.id = req.id.clone();
            return err;
        }
    };
    let Some(text) = map
        .get("text")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return RpcResponse::err(
            req.id.clone(),
            ERR_INVALID_PARAMS,
            "text must be a non-empty string",
        );
    };
    let requested_cal = match map.get("calendar") {
        None | Some(Value::Null) => None,
        Some(value) => match value.as_str().map(str::trim).filter(|s| !s.is_empty()) {
            Some(cal) => Some(cal),
            None => {
                return RpcResponse::err(
                    req.id.clone(),
                    ERR_INVALID_PARAMS,
                    "calendar must be a non-empty string",
                );
            }
        },
    };

    let mut repo = VdirRepository::new(ctx.vdir_root.to_path_buf());
    let mut store = match repo.load() {
        Ok(loaded) => loaded.store,
        Err(err) => {
            return RpcResponse::err(
                req.id.clone(),
                ERR_INTERNAL,
                format!("failed to load vdir: {err}"),
            );
        }
    };

    if store.collections().is_empty() {
        let personal = CalendarCollection::local(
            CalendarId::slugify("personal"),
            "Personal",
            CalendarColor::from(PaletteRole::Blue),
        );
        if let Err(err) = repo.save_collection(&personal) {
            return RpcResponse::err(
                req.id.clone(),
                ERR_INTERNAL,
                format!("failed to create default collection: {err}"),
            );
        }
        store.upsert_collection(personal);
    }

    let (default_calendar, explicit_calendar) = if let Some(target) = requested_cal {
        let matched = store.collections().iter().find(|c| {
            c.id.as_str().eq_ignore_ascii_case(target)
                || c.display_name.eq_ignore_ascii_case(target)
                || c.id == CalendarId::slugify(target)
        });
        let Some(col) = matched else {
            return RpcResponse::err(
                req.id.clone(),
                ERR_INVALID_PARAMS,
                format!("unknown calendar {target:?}"),
            );
        };
        if col.read_only {
            return RpcResponse::err(
                req.id.clone(),
                ERR_INVALID_PARAMS,
                format!("calendar {:?} is read-only", col.id.as_str()),
            );
        }
        (col.id.clone(), Some(col.id.clone()))
    } else {
        let Some(col) = store
            .collections()
            .iter()
            .find(|c| !c.read_only && c.visible)
            .or_else(|| store.collections().iter().find(|c| !c.read_only))
        else {
            return RpcResponse::err(
                req.id.clone(),
                ERR_INTERNAL,
                "no writable calendar collection available",
            );
        };
        (col.id.clone(), None)
    };

    let qa_ctx = QuickAddContext {
        now: ctx.now.with_timezone(&ctx.display_tz).naive_local(),
        zone: ctx.display_tz,
        calendars: store.collections(),
        default_calendar,
        default_duration: Duration::hours(1),
    };
    let preview = match QuickAddPreview::parse(text, &qa_ctx) {
        Ok(preview) => preview,
        Err(err) => return RpcResponse::err(req.id.clone(), ERR_INVALID_PARAMS, err.to_string()),
    };
    let mut draft = preview.into_draft();
    if let Some(cal_id) = explicit_calendar {
        draft.calendar_id = cal_id;
    }
    let summary = draft.summary.trim().to_owned();
    let calendar_id = draft.calendar_id.clone();
    let start = match draft.timing.in_zone(ctx.display_tz) {
        OccurrenceSpan::AllDay { start, .. } => start.format("%Y-%m-%d").to_string(),
        OccurrenceSpan::Timed { start, .. } => start.to_rfc3339(),
    };

    let uid = EventUid::generate();
    let changes = match store.create(draft, uid.clone(), ctx.now) {
        Ok(changes) => changes,
        Err(err @ StoreError::Draft(_)) => {
            return RpcResponse::err(req.id.clone(), ERR_INVALID_PARAMS, err.to_string());
        }
        Err(err) => return RpcResponse::err(req.id.clone(), ERR_INTERNAL, err.to_string()),
    };
    if let Err(err) = repo.persist(&store, &changes) {
        return RpcResponse::err(
            req.id.clone(),
            ERR_INTERNAL,
            format!("failed to persist event: {err}"),
        );
    }

    RpcResponse::ok(
        req.id.clone(),
        json!({
            "uid": uid.as_str(),
            "summary": summary,
            "calendar_id": calendar_id.as_str(),
            "start": start,
        }),
    )
}

fn handle_reminders_list(req: &RpcRequest, ctx: &DataRpcContext<'_>) -> RpcResponse {
    let loaded = match VdirRepository::new(ctx.vdir_root.to_path_buf()).load() {
        Ok(loaded) => loaded,
        Err(err) => {
            return RpcResponse::err(
                req.id.clone(),
                ERR_INTERNAL,
                format!("failed to load vdir: {err}"),
            );
        }
    };
    let persisted = ReminderStateStore::load(ctx.reminder_state_path).unwrap_or_default();
    let mut scheduler = ReminderScheduler::new(ReminderConfig::default());
    persisted.apply_to_scheduler(&mut scheduler);

    let window = scheduler.window(ctx.now, ctx.display_tz);
    let occs = loaded.store.all_occurrences(window, ctx.display_tz);
    let plan = scheduler.evaluate(&occs, ctx.display_tz, ctx.now);
    let due: Vec<IpcReminderSummary> = plan.due.iter().map(reminder_to_ipc_summary).collect();
    let upcoming: Vec<IpcReminderSummary> =
        plan.upcoming.iter().map(reminder_to_ipc_summary).collect();
    RpcResponse::ok(req.id.clone(), json!({ "due": due, "upcoming": upcoming }))
}

fn handle_accounts_list(req: &RpcRequest, ctx: &DataRpcContext<'_>) -> RpcResponse {
    let registry = match ctx.accounts_path {
        Some(path) => match AccountsRegistry::load(path) {
            Ok(reg) => reg,
            Err(err) => {
                return RpcResponse::err(
                    req.id.clone(),
                    ERR_INTERNAL,
                    format!("failed to load accounts: {err}"),
                );
            }
        },
        None => AccountsRegistry::default(),
    };
    let accounts: Vec<IpcAccountSummary> = registry
        .accounts
        .into_iter()
        .map(|a| IpcAccountSummary {
            id: a.id,
            display_name: a.display_name,
            kind: a.kind,
            server_url: a.server_url,
            enabled: a.enabled,
            read_only: a.read_only,
        })
        .collect();
    RpcResponse::ok(req.id.clone(), json!({ "accounts": accounts }))
}

fn handle_status_get(req: &RpcRequest, ctx: &DataRpcContext<'_>) -> RpcResponse {
    let loaded = match VdirRepository::new(ctx.vdir_root.to_path_buf()).load() {
        Ok(loaded) => loaded,
        Err(err) => {
            return RpcResponse::err(
                req.id.clone(),
                ERR_INTERNAL,
                format!("failed to load vdir: {err}"),
            );
        }
    };
    let today = ctx.now.with_timezone(&ctx.display_tz).date_naive();
    let window = DateWindow::new(today - Duration::days(1), today + Duration::days(2));
    let occs = loaded.store.occurrences(window, ctx.display_tz);
    let snapshot = StatusBarSnapshot::build(&occs, ctx.display_tz, ctx.now);
    match serde_json::to_value(&snapshot) {
        Ok(value) => RpcResponse::ok(req.id.clone(), value),
        Err(err) => RpcResponse::err(
            req.id.clone(),
            ERR_INTERNAL,
            format!("failed to serialize status snapshot: {err}"),
        ),
    }
}
