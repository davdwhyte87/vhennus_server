//! Blue teddy bear: a rare prize that can appear during a tournament run.
//!
//! The game never decides. While a run is in play it sends a checkpoint every ~15 s; on some
//! of those the server rolls the dice and, on a hit, answers with a bear offer. The game then
//! shows the bear on the track, and if the player catches it the page claims the offer here.
//!
//! - An admin sets how many bears a tournament has (`bear_total`) and the prize per bear.
//! - Bears are released on a schedule, not left to a tiny per-checkpoint chance. A share of
//!   them is "due" as the tournament goes on (front-loaded, and at least one from the start),
//!   and the more players have been active in the last 48 hours, the more are due: at least one
//!   every 48 hours for every `PLAYERS_PER_BEAR` active players. A bear that is due drops to
//!   whoever is playing within about `DROP_WINDOW_H` of play, instead of trickling out at odds
//!   so long that hardly anyone ever sees one.
//! - Players who have already won are less likely to be picked again, so more people see one.
//! - A bear that isn't caught within a short window goes back into the pool.
//! - A player can win more than one bear, but only has one on their track at a time.
//!   Runs flagged by anti-cheat never get one.
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use actix_web::web::{Data, Json, Path, ReqData};
use actix_web::{get, patch, post, HttpResponse};
use chrono::{DateTime, Duration, Utc};
use log::{error, info};
use rand::Rng;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

use crate::games::controller::{bad, db_err, hash_token, ok, require_admin};
use crate::shared::auth::Claims;

/// How long a player has to catch a bear once the server has offered it.
const OFFER_TTL_S: i64 = 90;
/// Grace for the claim to travel back from the game after the bear was caught.
const CLAIM_GRACE_S: i64 = 15;
/// A bear can only appear from this checkpoint on (about 30 s into a run).
pub const MIN_SEQ: i64 = 2;
/// Never more likely than this on a single checkpoint, however few are left.
const MAX_CHANCE: f64 = 0.25;
/// Checkpoints per hour to assume before any runs have been played.
const FALLBACK_PER_HOUR: f64 = 120.0;
/// Window used to measure how busy the tournament is (active players and checkpoints).
const ACTIVE_WINDOW_H: i64 = 48;
/// For every this many players active in the last 48 hours, at least one bear is released
/// every 48 hours (on top of the time schedule, never beyond the tournament's total).
const PLAYERS_PER_BEAR: i64 = 15;
/// A bear that is due should turn up within about this much play across all players (hours).
const DROP_WINDOW_H: f64 = 0.5;
/// Shape of the time schedule: below 1 releases more bears early on.
const SCHEDULE_CURVE: f64 = 0.75;
/// How long tournament stats are cached between checkpoints.
const STATS_TTL_S: u64 = 60;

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

/// What players see about a tournament's bears. Never how many there are or how many are
/// left: that's for admins only.
#[derive(Debug, Clone, Serialize)]
pub struct BearInfo {
    pub prize: i32,
    /// At least one bear can still be found.
    pub available: bool,
    /// How many bears this player has caught in this tournament, and what they're worth.
    pub my_wins: i64,
    pub my_prize: i64,
}

#[derive(Clone, sqlx::FromRow)]
struct StatsRow {
    bear_total: i32,
    bear_prize: i32,
    starts_at: DateTime<Utc>,
    ends_at: DateTime<Utc>,
    is_cancelled: bool,
    /// Won bears plus offers still waiting to be caught.
    taken: i64,
    /// Bears won, or offered and still catchable, in the last 48 hours.
    taken_recent: i64,
    /// Different players who played this tournament in the last 48 hours.
    active_players: i64,
    /// Checkpoints (from the 2nd of each run) in the last 48 hours.
    recent_checkpoints: i64,
}

fn cache() -> &'static Mutex<HashMap<String, (Instant, StatsRow)>> {
    static C: OnceLock<Mutex<HashMap<String, (Instant, StatsRow)>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

fn forget_stats(tournament_id: &str) {
    if let Ok(mut c) = cache().lock() {
        c.remove(tournament_id);
    }
}

async fn stats(pool: &PgPool, tournament_id: &str) -> Result<Option<StatsRow>, sqlx::Error> {
    if let Ok(c) = cache().lock() {
        if let Some((at, row)) = c.get(tournament_id) {
            if at.elapsed().as_secs() < STATS_TTL_S {
                return Ok(Some(row.clone()));
            }
        }
    }
    let row = sqlx::query_as::<_, StatsRow>(
        "SELECT t.bear_total, t.bear_prize, t.starts_at, t.ends_at, t.is_cancelled,
                (SELECT COUNT(*) FROM tournament_bears b
                  WHERE b.tournament_id = t.id AND (b.status = 'WON' OR b.expires_at > NOW())) AS taken,
                (SELECT COUNT(*) FROM tournament_bears b
                  WHERE b.tournament_id = t.id AND b.offered_at > NOW() - make_interval(hours => $2)
                    AND (b.status = 'WON' OR b.expires_at > NOW())) AS taken_recent,
                (SELECT COUNT(DISTINCT r.user_name) FROM game_runs r
                  WHERE r.tournament_id = t.id AND r.issued_at > NOW() - make_interval(hours => $2)) AS active_players,
                (SELECT COALESCE(SUM(GREATEST(r.checkpoints - 1, 0)), 0)::BIGINT FROM game_runs r
                  WHERE r.tournament_id = t.id AND r.issued_at > NOW() - make_interval(hours => $2)) AS recent_checkpoints
         FROM tournaments t WHERE t.id = $1",
    )
    .bind(tournament_id)
    .bind(ACTIVE_WINDOW_H as i32)
    .fetch_optional(pool)
    .await?;
    if let (Some(r), Ok(mut c)) = (&row, cache().lock()) {
        c.insert(tournament_id.to_string(), (Instant::now(), r.clone()));
    }
    Ok(row)
}

/// How many bears the time schedule has released by `now`: front-loaded, and at least one
/// from the start so the first bear can be found on day one.
fn due_by_schedule(s: &StatsRow, now: DateTime<Utc>) -> i64 {
    let total = s.bear_total as i64;
    let length = (s.ends_at - s.starts_at).num_seconds().max(1) as f64;
    let frac = ((now - s.starts_at).num_seconds() as f64 / length).clamp(0.0, 1.0);
    ((total as f64 * frac.powf(SCHEDULE_CURVE)).ceil() as i64).clamp(1, total)
}

/// Bears that should be out on tracks right now and aren't yet.
fn ready(s: &StatsRow, now: DateTime<Utc>) -> i64 {
    let left = s.bear_total as i64 - s.taken;
    if s.bear_total <= 0 || s.is_cancelled || left <= 0 || now < s.starts_at || now >= s.ends_at {
        return 0;
    }
    let by_schedule = due_by_schedule(s, now) - s.taken;
    // Busy tournaments release bears faster: one per PLAYERS_PER_BEAR active players every 48 h.
    let by_players = (s.active_players + PLAYERS_PER_BEAR - 1) / PLAYERS_PER_BEAR - s.taken_recent;
    by_schedule.max(by_players).clamp(0, left)
}

/// Chance that one checkpoint gets a bear: the bears ready now, spread over the checkpoints
/// expected in the next `DROP_WINDOW_H` (or until the end, if that's sooner).
fn chance(s: &StatsRow, now: DateTime<Utc>) -> f64 {
    let ready = ready(s, now);
    if ready <= 0 {
        return 0.0;
    }
    let hours_left = ((s.ends_at - now).num_seconds() as f64 / 3600.0).max(0.05);
    let hours_seen = ((now - s.starts_at).num_seconds() as f64 / 3600.0).clamp(1.0, ACTIVE_WINDOW_H as f64);
    let per_hour = if s.recent_checkpoints > 0 {
        s.recent_checkpoints as f64 / hours_seen
    } else {
        FALLBACK_PER_HOUR
    };
    let window = DROP_WINDOW_H.min(hours_left);
    (ready as f64 / (per_hour * window).max(1.0)).min(MAX_CHANCE)
}

/// Called on an eligible checkpoint. Rolls the dice and, on a hit, reserves a bear for this run.
pub async fn maybe_offer(pool: &PgPool, tournament_id: &str, run_id: &str, user_name: &str) -> Option<BearOffer> {
    let s = match stats(pool, tournament_id).await {
        Ok(Some(s)) => s,
        Ok(None) => return None,
        Err(e) => {
            error!("bears: stats: {}", e);
            return None;
        }
    };
    let p = chance(&s, Utc::now());
    if p <= 0.0 {
        return None;
    }
    let hit = { rand::thread_rng().gen::<f64>() < p };
    if !hit {
        return None;
    }
    match reserve(pool, tournament_id, run_id, user_name).await {
        Ok(offer) => {
            if let Some(o) = &offer {
                forget_stats(tournament_id);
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

/// Re-checks the cap and the player inside a transaction (the tournament row is locked, so two
/// lucky players at once can't take more bears than there are) and records the offer.
async fn reserve(pool: &PgPool, tournament_id: &str, run_id: &str, user_name: &str) -> Result<Option<BearOffer>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let t: Option<(i32, i32)> = sqlx::query_as("SELECT bear_total, bear_prize FROM tournaments WHERE id = $1 FOR UPDATE")
        .bind(tournament_id)
        .fetch_optional(&mut *tx)
        .await?;
    let Some((total, prize)) = t else { return Ok(None) };
    // `on_track`: this player already has a bear running on their track right now.
    // `my_wins`: bears this player has already won in this tournament.
    let (taken, on_track, my_wins): (i64, i64, i64) = sqlx::query_as(
        "SELECT COUNT(*) FILTER (WHERE status = 'WON' OR expires_at > NOW()),
                COUNT(*) FILTER (WHERE user_name = $2 AND status = 'OFFERED' AND expires_at > NOW()),
                COUNT(*) FILTER (WHERE user_name = $2 AND status = 'WON')
         FROM tournament_bears WHERE tournament_id = $1",
    )
    .bind(tournament_id)
    .bind(user_name)
    .fetch_one(&mut *tx)
    .await?;
    if taken >= total as i64 || on_track > 0 {
        return Ok(None);
    }
    // Spread the bears around: each win halves a player's odds of being picked again. The bear
    // stays in the pool for someone else, so this doesn't slow the schedule down.
    if my_wins > 0 && rand::thread_rng().gen::<f64>() >= 0.5f64.powi(my_wins.min(10) as i32) {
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

/// Prize, and whether any bear is still out there, for the tournament page.
pub async fn public_info(pool: &PgPool, tournament_id: &str, user_name: &str) -> Option<BearInfo> {
    let row: Option<(i32, i32, i64, i64, i64)> = sqlx::query_as(
        "SELECT t.bear_total, t.bear_prize,
                (SELECT COUNT(*) FROM tournament_bears b WHERE b.tournament_id = t.id AND b.status = 'WON'),
                (SELECT COUNT(*) FROM tournament_bears b WHERE b.tournament_id = t.id AND b.status = 'WON' AND b.user_name = $2),
                (SELECT COALESCE(SUM(b.prize), 0)::BIGINT FROM tournament_bears b WHERE b.tournament_id = t.id AND b.status = 'WON' AND b.user_name = $2)
         FROM tournaments t WHERE t.id = $1",
    )
    .bind(tournament_id)
    .bind(user_name)
    .fetch_optional(pool)
    .await
    .unwrap_or(None);
    let (total, prize, won, my_wins, my_prize) = row?;
    if total <= 0 {
        return None;
    }
    Some(BearInfo { prize, available: won < total as i64, my_wins, my_prize })
}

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
            forget_stats(&tid);
            info!("bears: {} won {} (₦{})", claim.user_name, body.offer_id, prize);
            ok(ClaimBearResp { won: true, prize })
        }
        Ok(None) => bad("This bear got away"),
        Err(e) => db_err(e, "bear claim"),
    }
}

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
    pub won: i64,
    /// Offered right now and still catchable.
    pub active: i64,
    /// Offers that ran out before the player caught them (those bears went back in the pool).
    pub missed: i64,
    pub left: i64,
    /// Chance a single checkpoint gets a bear right now, for the admin's curiosity.
    pub chance_now: f64,
    pub winners: Vec<BearWinner>,
}

/// Admin: a tournament's bears, winners and payment status.
#[get("admin/tournaments/{id}/bears")]
pub async fn admin_tournament_bears(pool: Data<PgPool>, path: Path<String>, claim: ReqData<Claims>) -> HttpResponse {
    if let Some(r) = require_admin(&claim) {
        return r;
    }
    let tid = path.into_inner();
    forget_stats(&tid);
    let s = match stats(&pool, &tid).await {
        Ok(Some(s)) => s,
        Ok(None) => return bad("Tournament not found"),
        Err(e) => return db_err(e, "admin bears: stats"),
    };
    let counts: Result<(i64, i64, i64), _> = sqlx::query_as(
        "SELECT COUNT(*) FILTER (WHERE status = 'WON'),
                COUNT(*) FILTER (WHERE status = 'OFFERED' AND expires_at > NOW()),
                COUNT(*) FILTER (WHERE status = 'OFFERED' AND expires_at <= NOW())
         FROM tournament_bears WHERE tournament_id = $1",
    )
    .bind(&tid)
    .fetch_one(pool.get_ref())
    .await;
    let (won, active, missed) = match counts {
        Ok(c) => c,
        Err(e) => return db_err(e, "admin bears: counts"),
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
    ok(AdminBearsResp {
        bear_total: s.bear_total,
        bear_prize: s.bear_prize,
        won,
        active,
        missed,
        left: (s.bear_total as i64 - won - active).max(0),
        chance_now: chance(&s, Utc::now()),
        winners,
    })
}

#[derive(Debug, Deserialize)]
pub struct SetBearsReq {
    pub bear_total: i32,
    pub bear_prize: i32,
}

/// Admin: how many bears a tournament has and what each is worth (0 bears turns it off).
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
    match sqlx::query("UPDATE tournaments SET bear_total = $2, bear_prize = $3 WHERE id = $1")
        .bind(&tid)
        .bind(body.bear_total)
        .bind(body.bear_prize)
        .execute(pool.get_ref())
        .await
    {
        Ok(r) if r.rows_affected() == 0 => bad("Tournament not found"),
        Ok(_) => {
            forget_stats(&tid);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn row(total: i32, taken: i64, cps: i64, hours_in: i64, hours_left: i64, now: DateTime<Utc>) -> StatsRow {
        StatsRow {
            bear_total: total,
            bear_prize: 2000,
            starts_at: now - Duration::hours(hours_in),
            ends_at: now + Duration::hours(hours_left),
            is_cancelled: false,
            taken,
            taken_recent: 0,
            active_players: 0,
            recent_checkpoints: cps,
        }
    }

    #[test]
    fn first_bear_is_due_from_the_start() {
        let now = Utc::now();
        // 5 bears, 7-day tournament, 1 hour in, 100 eligible checkpoints an hour.
        let s = row(5, 0, 100, 1, 167, now);
        assert_eq!(ready(&s, now), 1);
        // One bear over the next half hour of play (50 checkpoints) → 1 in 50, not 1 in 16,700.
        assert!((chance(&s, now) - 1.0 / 50.0).abs() < 1e-9, "{}", chance(&s, now));
    }

    #[test]
    fn schedule_releases_more_as_time_passes() {
        let now = Utc::now();
        // Halfway through a 4-day tournament: ceil(8 × 0.5^0.75) = 5 bears due.
        assert_eq!(ready(&row(8, 0, 4_800, 48, 48, now), now), 5);
        assert_eq!(ready(&row(8, 5, 4_800, 48, 48, now), now), 0);
        assert_eq!(chance(&row(8, 5, 4_800, 48, 48, now), now), 0.0);
    }

    #[test]
    fn active_players_release_bears_faster() {
        let now = Utc::now();
        let mut s = row(20, 1, 4_800, 2, 166, now);
        assert_eq!(ready(&s, now), 0); // the schedule's single early bear is already taken
        s.active_players = 60; // 60 players in the last 48 h → 4 bears per 48 h
        s.taken_recent = 1;
        assert_eq!(ready(&s, now), 3);
        s.active_players = 1_000; // never more than are left
        assert_eq!(ready(&s, now), 19);
    }

    #[test]
    fn no_chance_when_none_left_or_outside_tournament() {
        let now = Utc::now();
        assert_eq!(chance(&row(5, 5, 2_400, 24, 96, now), now), 0.0);
        assert_eq!(chance(&row(0, 0, 2_400, 24, 96, now), now), 0.0);
        assert_eq!(chance(&row(5, 0, 2_400, -1, 96, now), now), 0.0);
    }

    #[test]
    fn capped_near_the_end() {
        let now = Utc::now();
        assert_eq!(chance(&row(5, 0, 10, 24, 0, now + Duration::minutes(1)), now), MAX_CHANCE);
    }
}
