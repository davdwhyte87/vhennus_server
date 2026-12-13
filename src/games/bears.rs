//! Blue teddy bear: a cash prize that appears during tournament runs, at Bear Hour.
//!
//! Every day from `bear_hour_start` (minutes after midnight, Lagos time; 19:00 by default) for
//! `bear_hour_minutes` (60 by default) the day's bears come out. Outside Bear Hour none appear.
//!
//! - Daily quota: the bears not yet won, shared evenly over the Bear Hours left (rounded up).
//!   Bears nobody catches roll over to the next day; the last Bear Hour releases all that's left.
//! - During the hour, each checkpoint of a clean tournament run may get a bear. The chance spreads
//!   the bears still due over the runs live right now and the time left, aiming to have them all
//!   out `FINISH_BEFORE_END_S` before the end; after that it climbs fast, so as long as anyone is
//!   playing the day's bears all go out.
//! - An offer that isn't caught within `OFFER_TTL_S` goes back into the pool.
//! - A player can win any number of bears, one at a time: a second bear is only offered once the
//!   first is caught or has got away. Runs flagged by anti-cheat never get one.
//! - Players see the counts: bears found, bears left, and how many are still out in this Bear Hour.
//!
//! Time zones: Bear Hour is worked out in Nigeria's fixed UTC+1 (no daylight saving), never in
//! the server's own time zone, so it is 7 pm in Lagos wherever the server runs. Everything stored
//! is UTC (TIMESTAMPTZ).
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use actix_web::web::{Data, Json, Path, ReqData};
use actix_web::{get, patch, post, HttpResponse};
use chrono::{DateTime, Duration, FixedOffset, NaiveDate, TimeZone, Utc};
use log::{error, info};
use rand::Rng;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

use crate::games::anticheat::RunProgressMap;
use crate::games::controller::{bad, db_err, hash_token, ok, require_admin};
use crate::shared::app_notify::{send_app_notification, FcmMessage, MessagePayload, Notification};
use crate::shared::auth::Claims;

/// How long a player has to catch a bear once the server has offered it.
const OFFER_TTL_S: i64 = 90;
/// Grace for the claim to travel back from the game after the bear was caught.
const CLAIM_GRACE_S: i64 = 15;
/// A bear can only appear from this checkpoint on (about 30 s into a run).
pub const MIN_SEQ: i64 = 2;
/// Never more likely than this on a single checkpoint.
const MAX_CHANCE: f64 = 0.25;
/// Nigeria (West Africa Time) is UTC+1 all year.
const LAGOS_OFFSET_S: i32 = 3600;
/// Aim to have the day's bears out this long before Bear Hour ends; after that the chance climbs.
const FINISH_BEFORE_END_S: i64 = 600;
/// Never spread the bears still due over less than this (stops a divide by ~0 at the very end).
const MIN_SPREAD_S: i64 = 120;
/// The game sends a checkpoint every 15 s.
const CHECKPOINTS_PER_RUN_HOUR: f64 = 3600.0 / 15.0;
/// A run counts as live if it checkpointed this recently.
const LIVE_RUN_S: i64 = 45;
/// How long tournament settings and counts are cached between checkpoints.
const SETTINGS_TTL_S: u64 = 60;
const COUNTS_TTL_S: u64 = 5;
/// Defaults for new tournaments (also in the migration).
pub const DEFAULT_HOUR_START_MIN: i32 = 19 * 60;
pub const DEFAULT_HOUR_MINUTES: i32 = 60;
/// Push notification this long before Bear Hour starts.
const NOTIFY_SOON_MIN: i64 = 10;

fn lagos() -> FixedOffset {
    FixedOffset::east_opt(LAGOS_OFFSET_S).expect("valid offset")
}

#[derive(Debug, Clone, Serialize)]
pub struct BearOffer {
    pub offer_id: String,
    /// Naira.
    pub prize: i32,
}

#[derive(Debug, Serialize)]
pub struct CheckpointResp {
    pub bear: Option<BearOffer>,
}

/// What players see about a tournament's bears.
#[derive(Debug, Clone, Serialize)]
pub struct BearInfo {
    pub prize: i32,
    /// At least one bear can still be found.
    pub available: bool,
    pub total: i32,
    /// Bears found so far, by anyone.
    pub won: i64,
    /// Bears not found yet.
    pub left: i64,
    /// Bear Hour is on right now.
    pub live: bool,
    /// The Bear Hour on now, or the next one (None when there are no more).
    pub hour_starts_at: Option<DateTime<Utc>>,
    pub hour_ends_at: Option<DateTime<Utc>>,
    /// Bears still to be found in that Bear Hour (the one on now, or the next one's share).
    pub left_this_hour: i64,
    /// How many bears this player has caught in this tournament, and what they're worth.
    pub my_wins: i64,
    pub my_prize: i64,
    /// How many bears this player has caught in the Bear Hour on now (they can keep winning).
    pub my_wins_this_hour: i64,
    /// Deprecated: always false now that a player can win any number of bears. Kept so app
    /// versions still cached on players' phones keep showing "bears are running loose".
    pub caught_this_hour: bool,
}

#[derive(Clone, sqlx::FromRow)]
struct Settings {
    bear_total: i32,
    bear_prize: i32,
    starts_at: DateTime<Utc>,
    ends_at: DateTime<Utc>,
    is_cancelled: bool,
    bear_hour_start: i32,
    bear_hour_minutes: i32,
}

/// One Bear Hour, cut to the tournament's start and end.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Window {
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
}

#[derive(Clone, Copy, Debug, Default, sqlx::FromRow)]
struct Counts {
    /// Bears won so far.
    won: i64,
    /// Offers out right now and still catchable.
    out_now: i64,
    /// Bears won before this Bear Hour started.
    won_before: i64,
    /// Offered in this Bear Hour and won, or still catchable.
    taken_window: i64,
    /// Won in this Bear Hour.
    won_window: i64,
}

/// Every Bear Hour of the tournament (in Lagos time), cut to its start and end.
fn windows(s: &Settings) -> Vec<Window> {
    let mut v = Vec::new();
    if s.bear_hour_minutes <= 0 {
        return v;
    }
    let tz = lagos();
    // Start a day early: yesterday's Bear Hour may run past midnight into the tournament.
    let Some(mut day) = s.starts_at.with_timezone(&tz).date_naive().pred_opt() else { return v };
    let last = s.ends_at.with_timezone(&tz).date_naive();
    while day <= last {
        if let Some(start) = hour_start_on(day, s.bear_hour_start) {
            let end = start + Duration::minutes(s.bear_hour_minutes as i64);
            let (a, b) = (start.max(s.starts_at), end.min(s.ends_at));
            if b > a {
                v.push(Window { start: a, end: b });
            }
        }
        let Some(next) = day.succ_opt() else { break };
        day = next;
    }
    v
}

/// When Bear Hour starts on a given Lagos date, in UTC.
fn hour_start_on(day: NaiveDate, start_min: i32) -> Option<DateTime<Utc>> {
    let naive = day.and_hms_opt(0, 0, 0)? + Duration::minutes(start_min as i64);
    lagos().from_local_datetime(&naive).single().map(|d| d.with_timezone(&Utc))
}

/// The Bear Hour on now, or the next one, with its index in `ws`. None when there are no more.
fn current_or_next(ws: &[Window], now: DateTime<Utc>) -> Option<(usize, Window)> {
    ws.iter().enumerate().find(|(_, w)| w.end > now).map(|(i, w)| (i, *w))
}

/// Bears for the Bear Hour at index `idx`: what's left, shared over the Bear Hours left.
fn quota(total: i32, won_before: i64, idx: usize, n_windows: usize) -> i64 {
    let left = (total as i64 - won_before).max(0);
    let hours_left = n_windows.saturating_sub(idx).max(1) as i64;
    (left + hours_left - 1) / hours_left
}

/// Bears that should come out now in this Bear Hour and haven't yet.
fn ready(s: &Settings, c: &Counts, idx: usize, n_windows: usize) -> i64 {
    let left_overall = s.bear_total as i64 - c.won - c.out_now;
    let due = quota(s.bear_total, c.won_before, idx, n_windows) - c.taken_window;
    due.min(left_overall).max(0)
}

/// Chance that one checkpoint gets a bear: the bears still due, spread over the checkpoints the
/// live runs will send between now and `FINISH_BEFORE_END_S` before the end.
fn chance(s: &Settings, c: &Counts, idx: usize, n_windows: usize, w: Window, now: DateTime<Utc>, live_runs: usize) -> f64 {
    if s.bear_total <= 0 || s.is_cancelled || now < w.start || now >= w.end {
        return 0.0;
    }
    let ready = ready(s, c, idx, n_windows);
    if ready <= 0 {
        return 0.0;
    }
    let spread_s = ((w.end - now).num_seconds() - FINISH_BEFORE_END_S).max(MIN_SPREAD_S);
    let expected = live_runs.max(1) as f64 * CHECKPOINTS_PER_RUN_HOUR * spread_s as f64 / 3600.0;
    (ready as f64 / expected.max(1.0)).min(MAX_CHANCE)
}

// ---- Caches ----------------------------------------------------------------------------------

fn settings_cache() -> &'static Mutex<HashMap<String, (Instant, Settings)>> {
    static C: OnceLock<Mutex<HashMap<String, (Instant, Settings)>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

fn counts_cache() -> &'static Mutex<HashMap<String, (Instant, DateTime<Utc>, Counts)>> {
    static C: OnceLock<Mutex<HashMap<String, (Instant, DateTime<Utc>, Counts)>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

fn forget(tournament_id: &str) {
    if let Ok(mut c) = settings_cache().lock() {
        c.remove(tournament_id);
    }
    forget_counts(tournament_id);
}

fn forget_counts(tournament_id: &str) {
    if let Ok(mut c) = counts_cache().lock() {
        c.remove(tournament_id);
    }
}

async fn settings(pool: &PgPool, tournament_id: &str, use_cache: bool) -> Result<Option<Settings>, sqlx::Error> {
    if use_cache {
        if let Ok(c) = settings_cache().lock() {
            if let Some((at, row)) = c.get(tournament_id) {
                if at.elapsed().as_secs() < SETTINGS_TTL_S {
                    return Ok(Some(row.clone()));
                }
            }
        }
    }
    let row = sqlx::query_as::<_, Settings>(
        "SELECT bear_total, bear_prize, starts_at, ends_at, is_cancelled, bear_hour_start, bear_hour_minutes
         FROM tournaments WHERE id = $1",
    )
    .bind(tournament_id)
    .fetch_optional(pool)
    .await?;
    if let (Some(r), Ok(mut c)) = (&row, settings_cache().lock()) {
        c.insert(tournament_id.to_string(), (Instant::now(), r.clone()));
    }
    Ok(row)
}

async fn counts(pool: &PgPool, tournament_id: &str, w: Window, use_cache: bool) -> Result<Counts, sqlx::Error> {
    if use_cache {
        if let Ok(c) = counts_cache().lock() {
            if let Some((at, start, row)) = c.get(tournament_id) {
                if *start == w.start && at.elapsed().as_secs() < COUNTS_TTL_S {
                    return Ok(*row);
                }
            }
        }
    }
    let row = sqlx::query_as::<_, Counts>(
        "SELECT COUNT(*) FILTER (WHERE status = 'WON') AS won,
                COUNT(*) FILTER (WHERE status = 'OFFERED' AND expires_at > NOW()) AS out_now,
                COUNT(*) FILTER (WHERE status = 'WON' AND won_at < $2) AS won_before,
                COUNT(*) FILTER (WHERE offered_at >= $2 AND offered_at < $3
                                   AND (status = 'WON' OR expires_at > NOW())) AS taken_window,
                COUNT(*) FILTER (WHERE offered_at >= $2 AND offered_at < $3 AND status = 'WON') AS won_window
         FROM tournament_bears WHERE tournament_id = $1",
    )
    .bind(tournament_id)
    .bind(w.start)
    .bind(w.end)
    .fetch_one(pool)
    .await?;
    if let Ok(mut c) = counts_cache().lock() {
        c.insert(tournament_id.to_string(), (Instant::now(), w.start, row));
    }
    Ok(row)
}

/// Clean tournament runs that checkpointed in the last `LIVE_RUN_S` seconds.
fn live_runs(runs: &RunProgressMap, tournament_id: &str, now: DateTime<Utc>) -> usize {
    runs.iter()
        .filter(|r| {
            r.tournament_id.as_deref() == Some(tournament_id)
                && r.flag.is_none()
                && (now - r.last_at).num_seconds() < LIVE_RUN_S
        })
        .count()
}

// ---- Offering a bear -------------------------------------------------------------------------

/// Called on an eligible checkpoint. Outside Bear Hour it does nothing; during it, rolls the dice
/// and on a hit reserves a bear for this run.
pub async fn maybe_offer(
    pool: &PgPool,
    runs: &RunProgressMap,
    tournament_id: &str,
    run_id: &str,
    user_name: &str,
) -> Option<BearOffer> {
    let s = match settings(pool, tournament_id, true).await {
        Ok(Some(s)) => s,
        Ok(None) => return None,
        Err(e) => {
            error!("bears: settings: {}", e);
            return None;
        }
    };
    if s.bear_total <= 0 || s.is_cancelled {
        return None;
    }
    let now = Utc::now();
    let ws = windows(&s);
    let (idx, w) = current_or_next(&ws, now)?;
    if now < w.start {
        return None; // not Bear Hour
    }
    let c = match counts(pool, tournament_id, w, true).await {
        Ok(c) => c,
        Err(e) => {
            error!("bears: counts: {}", e);
            return None;
        }
    };
    let p = chance(&s, &c, idx, ws.len(), w, now, live_runs(runs, tournament_id, now));
    if p <= 0.0 {
        return None;
    }
    let hit = { rand::thread_rng().gen::<f64>() < p };
    if !hit {
        return None;
    }
    let quota = quota(s.bear_total, c.won_before, idx, ws.len());
    match reserve(pool, tournament_id, run_id, user_name, w, quota).await {
        Ok(offer) => {
            if let Some(o) = &offer {
                forget_counts(tournament_id);
                info!("bears: offered {} to {} (run {}, chance {:.4})", o.offer_id, user_name, run_id, p);
            }
            offer
        }
        Err(e) => {
            error!("bears: reserve: {}", e);
            None
        }
    }
}

/// Re-checks the caps and the player inside a transaction (the tournament row is locked, so two
/// lucky players at once can't take more bears than there are) and records the offer.
async fn reserve(
    pool: &PgPool,
    tournament_id: &str,
    run_id: &str,
    user_name: &str,
    w: Window,
    quota: i64,
) -> Result<Option<BearOffer>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let t: Option<(i32, i32)> = sqlx::query_as("SELECT bear_total, bear_prize FROM tournaments WHERE id = $1 FOR UPDATE")
        .bind(tournament_id)
        .fetch_optional(&mut *tx)
        .await?;
    let Some((total, prize)) = t else { return Ok(None) };
    // taken: won, or out and catchable. taken_window: the same, offered in this Bear Hour.
    // mine_open: this player already has a bear on their track (one at a time; no cap on wins).
    let (taken, taken_window, mine_open): (i64, i64, i64) = sqlx::query_as(
        "SELECT COUNT(*) FILTER (WHERE status = 'WON' OR expires_at > NOW()),
                COUNT(*) FILTER (WHERE offered_at >= $3 AND offered_at < $4 AND (status = 'WON' OR expires_at > NOW())),
                COUNT(*) FILTER (WHERE user_name = $2 AND status = 'OFFERED' AND expires_at > NOW())
         FROM tournament_bears WHERE tournament_id = $1",
    )
    .bind(tournament_id)
    .bind(user_name)
    .bind(w.start)
    .bind(w.end)
    .fetch_one(&mut *tx)
    .await?;
    if taken >= total as i64 || taken_window >= quota || mine_open > 0 {
        return Ok(None);
    }
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO tournament_bears(id, tournament_id, user_name, run_id, prize, expires_at)
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(&id)
    .bind(tournament_id)
    .bind(user_name)
    .bind(run_id)
    .bind(prize)
    .bind(Utc::now() + Duration::seconds(OFFER_TTL_S))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Some(BearOffer { offer_id: id, prize }))
}

// ---- What players see ------------------------------------------------------------------------

/// Bear Hour and the bear counts, for the tournament and play pages.
pub async fn public_info(pool: &PgPool, tournament_id: &str, user_name: &str) -> Option<BearInfo> {
    let s = settings(pool, tournament_id, true).await.ok()??;
    if s.bear_total <= 0 {
        return None;
    }
    let now = Utc::now();
    let ws = windows(&s);
    let cur = current_or_next(&ws, now);
    // Counts against the current/next Bear Hour (any window works when there are none left).
    let w = cur.map(|(_, w)| w).unwrap_or(Window { start: s.ends_at, end: s.ends_at });
    let c = counts(pool, tournament_id, w, true).await.ok()?;
    let mine: (i64, i64, i64) = sqlx::query_as(
        "SELECT COUNT(*) FILTER (WHERE status = 'WON'),
                COALESCE(SUM(prize) FILTER (WHERE status = 'WON'), 0)::BIGINT,
                COUNT(*) FILTER (WHERE status = 'WON' AND offered_at >= $3 AND offered_at < $4)
         FROM tournament_bears WHERE tournament_id = $1 AND user_name = $2",
    )
    .bind(tournament_id)
    .bind(user_name)
    .bind(w.start)
    .bind(w.end)
    .fetch_one(pool)
    .await
    .ok()?;
    let left = (s.bear_total as i64 - c.won).max(0);
    let live = !s.is_cancelled && cur.map(|(_, w)| now >= w.start).unwrap_or(false);
    let left_this_hour = match cur {
        Some((idx, _)) if !s.is_cancelled => {
            // Before the hour starts, `won_window` is 0 and this is its share of the bears.
            (quota(s.bear_total, c.won_before, idx, ws.len()) - c.won_window).clamp(0, left)
        }
        _ => 0,
    };
    Some(BearInfo {
        prize: s.bear_prize,
        available: left > 0 && cur.is_some() && !s.is_cancelled,
        total: s.bear_total,
        won: c.won,
        left,
        live,
        hour_starts_at: cur.map(|(_, w)| w.start),
        hour_ends_at: cur.map(|(_, w)| w.end),
        left_this_hour,
        my_wins: mine.0,
        my_prize: mine.1,
        my_wins_this_hour: if live { mine.2 } else { 0 },
        caught_this_hour: false,
    })
}

// ---- Claiming --------------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct ClaimBearReq {
    pub run_token: String,
    pub offer_id: String,
}

#[derive(Debug, Serialize)]
pub struct ClaimBearResp {
    pub won: bool,
    pub prize: i32,
}

/// The player caught the bear the server offered this run.
#[post("run/{id}/bear/claim")]
pub async fn claim_bear(
    pool: Data<PgPool>,
    path: Path<String>,
    body: Json<ClaimBearReq>,
    claim: ReqData<Claims>,
) -> HttpResponse {
    let run_id = path.into_inner();
    let token_hash = hash_token(&body.run_token);
    let mine: Result<Option<(String,)>, _> =
        sqlx::query_as("SELECT id FROM game_runs WHERE id = $1 AND user_name = $2 AND token_hash = $3")
            .bind(&run_id)
            .bind(&claim.user_name)
            .bind(&token_hash)
            .fetch_optional(pool.get_ref())
            .await;
    match mine {
        Ok(Some(_)) => {}
        Ok(None) => return bad("Not your run"),
        Err(e) => return db_err(e, "bear claim: run"),
    }
    let won: Result<Option<(i32, String)>, _> = sqlx::query_as(
        "UPDATE tournament_bears SET status = 'WON', won_at = NOW()
         WHERE id = $1 AND run_id = $2 AND user_name = $3 AND status = 'OFFERED'
           AND expires_at > NOW() - make_interval(secs => $4)
         RETURNING prize, tournament_id",
    )
    .bind(&body.offer_id)
    .bind(&run_id)
    .bind(&claim.user_name)
    .bind(CLAIM_GRACE_S as f64)
    .fetch_optional(pool.get_ref())
    .await;
    match won {
        Ok(Some((prize, tid))) => {
            forget_counts(&tid);
            info!("bears: {} won {} (₦{})", claim.user_name, body.offer_id, prize);
            ok(ClaimBearResp { won: true, prize })
        }
        Ok(None) => bad("This bear got away"),
        Err(e) => db_err(e, "bear claim"),
    }
}

// ---- Admin -----------------------------------------------------------------------------------

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct BearWinner {
    pub id: String,
    pub user_name: String,
    pub name: Option<String>,
    pub image: Option<String>,
    pub prize: i32,
    pub won_at: Option<DateTime<Utc>>,
    pub paid_at: Option<DateTime<Utc>>,
    pub paid_by: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct AdminBearsResp {
    pub bear_total: i32,
    pub bear_prize: i32,
    /// Bear Hour start, minutes after midnight Lagos time (1140 = 7:00 pm), and its length.
    pub bear_hour_start: i32,
    pub bear_hour_minutes: i32,
    pub won: i64,
    /// Offered right now and still catchable.
    pub active: i64,
    /// Offers that ran out before the player caught them (those bears went back in the pool).
    pub missed: i64,
    pub left: i64,
    /// Bear Hour is on right now.
    pub live: bool,
    /// The Bear Hour on now, or the next one.
    pub hour_starts_at: Option<DateTime<Utc>>,
    pub hour_ends_at: Option<DateTime<Utc>>,
    /// Bear Hours left, counting the one on now.
    pub hours_left: i64,
    /// Bears for the current/next Bear Hour, and how many of them have been found.
    pub quota_this_hour: i64,
    pub won_this_hour: i64,
    /// Runs playing this tournament right now.
    pub live_runs: i64,
    /// Chance a single checkpoint gets a bear right now.
    pub chance_now: f64,
    pub winners: Vec<BearWinner>,
}

/// Admin: a tournament's bears, Bear Hour, winners and payment status.
#[get("admin/tournaments/{id}/bears")]
pub async fn admin_tournament_bears(
    pool: Data<PgPool>,
    runs: Data<RunProgressMap>,
    path: Path<String>,
    claim: ReqData<Claims>,
) -> HttpResponse {
    if let Some(r) = require_admin(&claim) {
        return r;
    }
    let tid = path.into_inner();
    let s = match settings(&pool, &tid, false).await {
        Ok(Some(s)) => s,
        Ok(None) => return bad("Tournament not found"),
        Err(e) => return db_err(e, "admin bears: settings"),
    };
    let now = Utc::now();
    let ws = windows(&s);
    let cur = current_or_next(&ws, now);
    let w = cur.map(|(_, w)| w).unwrap_or(Window { start: s.ends_at, end: s.ends_at });
    let c = match counts(&pool, &tid, w, false).await {
        Ok(c) => c,
        Err(e) => return db_err(e, "admin bears: counts"),
    };
    let missed: i64 = match sqlx::query_as::<_, (i64,)>(
        "SELECT COUNT(*) FROM tournament_bears WHERE tournament_id = $1 AND status = 'OFFERED' AND expires_at <= NOW()",
    )
    .bind(&tid)
    .fetch_one(pool.get_ref())
    .await
    {
        Ok((n,)) => n,
        Err(e) => return db_err(e, "admin bears: missed"),
    };
    let winners = match sqlx::query_as::<_, BearWinner>(
        "SELECT b.id, b.user_name, p.name, p.image, b.prize, b.won_at, b.paid_at, b.paid_by
         FROM tournament_bears b LEFT JOIN profiles p ON p.user_name = b.user_name
         WHERE b.tournament_id = $1 AND b.status = 'WON' ORDER BY b.won_at ASC",
    )
    .bind(&tid)
    .fetch_all(pool.get_ref())
    .await
    {
        Ok(w) => w,
        Err(e) => return db_err(e, "admin bears: winners"),
    };
    let live_now = live_runs(&runs, &tid, now);
    let (quota_this_hour, chance_now) = match cur {
        Some((idx, w)) => (
            quota(s.bear_total, c.won_before, idx, ws.len()),
            chance(&s, &c, idx, ws.len(), w, now, live_now),
        ),
        None => (0, 0.0),
    };
    ok(AdminBearsResp {
        bear_total: s.bear_total,
        bear_prize: s.bear_prize,
        bear_hour_start: s.bear_hour_start,
        bear_hour_minutes: s.bear_hour_minutes,
        won: c.won,
        active: c.out_now,
        missed,
        left: (s.bear_total as i64 - c.won - c.out_now).max(0),
        live: cur.map(|(_, w)| now >= w.start).unwrap_or(false),
        hour_starts_at: cur.map(|(_, w)| w.start),
        hour_ends_at: cur.map(|(_, w)| w.end),
        hours_left: cur.map(|(i, _)| (ws.len() - i) as i64).unwrap_or(0),
        quota_this_hour,
        won_this_hour: c.won_window,
        live_runs: live_now as i64,
        chance_now,
        winners,
    })
}

#[derive(Debug, Deserialize)]
pub struct SetBearsReq {
    pub bear_total: i32,
    pub bear_prize: i32,
    /// Minutes after midnight, Lagos time (1140 = 7:00 pm). Unchanged if left out.
    pub bear_hour_start: Option<i32>,
    /// Unchanged if left out.
    pub bear_hour_minutes: Option<i32>,
}

/// Admin: how many bears a tournament has, what each is worth (0 bears turns it off), and when
/// Bear Hour is.
#[patch("admin/tournaments/{id}/bears")]
pub async fn admin_set_bears(
    pool: Data<PgPool>,
    path: Path<String>,
    body: Json<SetBearsReq>,
    claim: ReqData<Claims>,
) -> HttpResponse {
    if let Some(r) = require_admin(&claim) {
        return r;
    }
    if !(0..=100).contains(&body.bear_total) {
        return bad("Bears must be between 0 and 100");
    }
    if !(0..=1_000_000).contains(&body.bear_prize) {
        return bad("Prize must be between 0 and 1,000,000");
    }
    if let Some(m) = body.bear_hour_start {
        if !(0..24 * 60).contains(&m) {
            return bad("Bear Hour must start between 00:00 and 23:59");
        }
    }
    if let Some(m) = body.bear_hour_minutes {
        if !(15..=240).contains(&m) {
            return bad("Bear Hour must last between 15 minutes and 4 hours");
        }
    }
    let tid = path.into_inner();
    let won: i64 = match sqlx::query_as::<_, (i64,)>(
        "SELECT COUNT(*) FROM tournament_bears WHERE tournament_id = $1 AND status = 'WON'",
    )
    .bind(&tid)
    .fetch_one(pool.get_ref())
    .await
    {
        Ok((n,)) => n,
        Err(e) => return db_err(e, "admin set bears: won"),
    };
    if (body.bear_total as i64) < won {
        return bad("That's fewer bears than have already been won");
    }
    match sqlx::query(
        "UPDATE tournaments SET bear_total = $2, bear_prize = $3,
                bear_hour_start = COALESCE($4, bear_hour_start),
                bear_hour_minutes = COALESCE($5, bear_hour_minutes)
         WHERE id = $1",
    )
    .bind(&tid)
    .bind(body.bear_total)
    .bind(body.bear_prize)
    .bind(body.bear_hour_start)
    .bind(body.bear_hour_minutes)
    .execute(pool.get_ref())
    .await
    {
        Ok(r) if r.rows_affected() == 0 => bad("Tournament not found"),
        Ok(_) => {
            forget(&tid);
            ok(true)
        }
        Err(e) => db_err(e, "admin set bears"),
    }
}

#[derive(Debug, Deserialize)]
pub struct MarkPaidReq {
    pub paid: bool,
}

/// Admin: mark a bear winner as paid (or undo it).
#[post("admin/bears/{id}/paid")]
pub async fn admin_mark_bear_paid(
    pool: Data<PgPool>,
    path: Path<String>,
    body: Json<MarkPaidReq>,
    claim: ReqData<Claims>,
) -> HttpResponse {
    if let Some(r) = require_admin(&claim) {
        return r;
    }
    let q = if body.paid {
        "UPDATE tournament_bears SET paid_at = NOW(), paid_by = $2 WHERE id = $1 AND status = 'WON'"
    } else {
        "UPDATE tournament_bears SET paid_at = NULL, paid_by = NULL WHERE id = $1 AND status = 'WON' AND $2 <> ''"
    };
    match sqlx::query(q)
        .bind(path.into_inner())
        .bind(&claim.user_name)
        .execute(pool.get_ref())
        .await
    {
        Ok(r) if r.rows_affected() == 0 => bad("Bear winner not found"),
        Ok(_) => ok(true),
        Err(e) => db_err(e, "admin bear paid"),
    }
}

// ---- Push notifications ----------------------------------------------------------------------

/// Which Bear Hour notice is due at `now`, if any: "soon" in the `NOTIFY_SOON_MIN` minutes
/// before it starts, "live" in its first 5 minutes.
fn notice_due(w: Window, now: DateTime<Utc>) -> Option<&'static str> {
    if now >= w.start - Duration::minutes(NOTIFY_SOON_MIN) && now < w.start - Duration::minutes(NOTIFY_SOON_MIN - 2) {
        Some("soon")
    } else if now >= w.start && now < w.start + Duration::minutes(5) {
        Some("live")
    } else {
        None
    }
}

/// Runs for the life of the server: every 30 s, sends the Bear Hour push notifications that are
/// due to everyone in the tournament. Each notice goes out once per tournament per Bear Hour (the
/// `tournament_bear_notices` table remembers, so a restart doesn't send it twice).
pub async fn bear_hour_notifier(pool: PgPool) {
    info!("bears: Bear Hour notifier started");
    loop {
        if let Err(e) = send_due_notices(&pool).await {
            error!("bears: notifier: {}", e);
        }
        tokio::time::sleep(std::time::Duration::from_secs(30)).await;
    }
}

async fn send_due_notices(pool: &PgPool) -> Result<(), sqlx::Error> {
    let now = Utc::now();
    let live: Vec<(String, String)> = sqlx::query_as(
        "SELECT id, title FROM tournaments
         WHERE bear_total > 0 AND NOT is_cancelled AND starts_at < NOW() + INTERVAL '1 day' AND ends_at > NOW()",
    )
    .fetch_all(pool)
    .await?;
    for (tid, title) in live {
        let Some(s) = settings(pool, &tid, false).await? else { continue };
        let ws = windows(&s);
        let Some((idx, w)) = current_or_next(&ws, now) else { continue };
        let Some(kind) = notice_due(w, now) else { continue };
        let c = counts(pool, &tid, w, false).await?;
        let bears = (quota(s.bear_total, c.won_before, idx, ws.len()) - c.won_window).max(0);
        if bears <= 0 {
            continue;
        }
        // Claim this notice; if another server process (or an earlier loop) already sent it, skip.
        let fresh = sqlx::query(
            "INSERT INTO tournament_bear_notices(tournament_id, hour_starts_at, kind) VALUES ($1, $2, $3)
             ON CONFLICT DO NOTHING",
        )
        .bind(&tid)
        .bind(w.start)
        .bind(kind)
        .execute(pool)
        .await?
        .rows_affected()
            == 1;
        if !fresh {
            continue;
        }
        let bear_word = if bears == 1 { "bear" } else { "bears" };
        let (head, body) = if kind == "soon" {
            (
                "🧸 Bear Hour starts in 10 minutes".to_string(),
                format!("{} blue teddy {} worth ₦{} each are coming in {}. Get ready!", bears, bear_word, s.bear_prize, title),
            )
        } else {
            (
                "🧸 Bear Hour is ON".to_string(),
                format!("{} blue teddy {} worth ₦{} each are out in {} right now. Run!", bears, bear_word, s.bear_prize, title),
            )
        };
        let tokens: Vec<(String,)> = sqlx::query_as(
            "SELECT p.app_f_token FROM tournament_entries e JOIN profiles p ON p.user_name = e.user_name
             WHERE e.tournament_id = $1 AND p.app_f_token IS NOT NULL AND p.app_f_token <> ''",
        )
        .bind(&tid)
        .fetch_all(pool)
        .await?;
        info!("bears: Bear Hour '{}' notice for {} to {} players", kind, tid, tokens.len());
        let (head, body, tid2) = (head.clone(), body.clone(), tid.clone());
        // Sending can take a while for many players: don't hold up the loop.
        actix_rt::spawn(async move {
            for (token,) in tokens {
                let mut data = HashMap::new();
                data.insert("type".to_string(), "bear_hour".to_string());
                data.insert("tournament_id".to_string(), tid2.clone());
                let payload = FcmMessage {
                    message: MessagePayload {
                        token,
                        notification: Notification { title: head.clone(), body: body.clone() },
                        data: Some(data),
                    },
                };
                if let Err(e) = send_app_notification(payload).await {
                    error!("bears: push: {}", e);
                }
            }
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    /// A tournament from Mon 9 am to Fri 11 pm, Lagos time, with Bear Hour at 7 pm.
    fn tourney(total: i32) -> Settings {
        Settings {
            bear_total: total,
            bear_prize: 2000,
            starts_at: at("2026-12-14T09:00:00+01:00"),
            ends_at: at("2026-12-18T23:00:00+01:00"),
            is_cancelled: false,
            bear_hour_start: DEFAULT_HOUR_START_MIN,
            bear_hour_minutes: DEFAULT_HOUR_MINUTES,
        }
    }

    #[test]
    fn bear_hour_is_7pm_lagos_whatever_the_server_zone() {
        let ws = windows(&tourney(10));
        assert_eq!(ws.len(), 5);
        // 7 pm in Lagos is 18:00 UTC.
        assert_eq!(ws[0].start, at("2026-12-14T18:00:00Z"));
        assert_eq!(ws[0].end, at("2026-12-14T19:00:00Z"));
        assert_eq!(ws[4].start, at("2026-12-18T18:00:00Z"));
    }

    #[test]
    fn windows_are_cut_to_the_tournament() {
        let mut s = tourney(10);
        s.starts_at = at("2026-12-14T19:30:00+01:00"); // starts halfway through Bear Hour
        s.ends_at = at("2026-12-16T19:20:00+01:00"); // ends 20 minutes into one
        let ws = windows(&s);
        assert_eq!(ws.len(), 3);
        assert_eq!(ws[0].start, at("2026-12-14T19:30:00+01:00"));
        assert_eq!(ws[2].end, at("2026-12-16T19:20:00+01:00"));
    }

    #[test]
    fn late_night_bear_hour_crossing_midnight() {
        let mut s = tourney(4);
        s.bear_hour_start = 23 * 60 + 30; // 11:30 pm for an hour
        let ws = windows(&s);
        // Mon..Thu full hours; Fri's would start after the 11 pm end, so it's left out.
        assert_eq!(ws.len(), 4);
        assert_eq!(ws[0].end, at("2026-12-15T00:30:00+01:00"));
    }

    #[test]
    fn daily_quota_shares_what_is_left() {
        // 10 bears, 5 Bear Hours: 2 a day.
        assert_eq!(quota(10, 0, 0, 5), 2);
        // Nobody played on day 1: day 2 gets 10 / 4 → 3.
        assert_eq!(quota(10, 0, 1, 5), 3);
        // Last Bear Hour releases everything left.
        assert_eq!(quota(10, 3, 4, 5), 7);
        // 3 bears over 5 days: 1 a day until they're gone.
        assert_eq!(quota(3, 0, 0, 5), 1);
        assert_eq!(quota(3, 3, 3, 5), 0);
    }

    #[test]
    fn no_bears_outside_bear_hour() {
        let s = tourney(10);
        let ws = windows(&s);
        let c = Counts::default();
        let before = at("2026-12-14T18:59:00+01:00");
        assert_eq!(chance(&s, &c, 0, ws.len(), ws[0], before, 50), 0.0);
        let after = at("2026-12-14T20:00:00+01:00");
        assert_eq!(chance(&s, &c, 0, ws.len(), ws[0], after, 50), 0.0);
    }

    #[test]
    fn spreads_the_days_bears_over_live_runs() {
        let s = tourney(10);
        let ws = windows(&s);
        let c = Counts::default();
        // 7:00 pm, 40 live runs, 2 bears due, 50 minutes to spread them over:
        // 40 × 240/h × 50/60 h = 8,000 checkpoints → 2 / 8,000.
        let p = chance(&s, &c, 0, ws.len(), ws[0], ws[0].start, 40);
        assert!((p - 2.0 / 8_000.0).abs() < 1e-12, "{}", p);
    }

    #[test]
    fn climbs_near_the_end_and_stops_when_the_quota_is_out() {
        let s = tourney(10);
        let ws = windows(&s);
        let c = Counts::default();
        let late = ws[0].end - Duration::minutes(3);
        // 2 bears still due 3 minutes from the end, 1 runner: spread over 2 min = 8 checkpoints.
        assert_eq!(chance(&s, &c, 0, ws.len(), ws[0], late, 1), MAX_CHANCE);
        let done = Counts { won: 2, won_window: 2, taken_window: 2, ..Default::default() };
        assert_eq!(chance(&s, &done, 0, ws.len(), ws[0], late, 1), 0.0);
        // Offers out but not yet caught count too.
        let out = Counts { out_now: 2, taken_window: 2, ..Default::default() };
        assert_eq!(chance(&s, &out, 0, ws.len(), ws[0], late, 1), 0.0);
    }

    #[test]
    fn missed_bears_come_back() {
        let s = tourney(10);
        let ws = windows(&s);
        // One bear was offered and missed: it's in no count, so 2 are still due.
        let c = Counts { won: 1, won_window: 1, taken_window: 1, ..Default::default() };
        assert_eq!(ready(&s, &c, 0, ws.len()), 1);
    }

    #[test]
    fn notices_fire_at_650_and_7() {
        let ws = windows(&tourney(10));
        let w = ws[0];
        assert_eq!(notice_due(w, at("2026-12-14T18:49:00+01:00")), None);
        assert_eq!(notice_due(w, at("2026-12-14T18:50:10+01:00")), Some("soon"));
        assert_eq!(notice_due(w, at("2026-12-14T19:00:20+01:00")), Some("live"));
        assert_eq!(notice_due(w, at("2026-12-14T19:06:00+01:00")), None);
    }
}
