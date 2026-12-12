//! Vhennus Games: game catalog, free tournaments, score runs and leaderboards.
use actix_web::web::{Data, Json, Path, Query, ReqData};
use actix_web::{get, patch, post, HttpResponse};
use chrono::Utc;
use log::error;
use rand::RngCore;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use sqlx::PgPool;

use crate::games::anticheat::{self, RunProgress, RunProgressMap};
use crate::games::bears;
use crate::games::models::*;
use crate::games::repository::{run_ttl, submit_grace, GamesRepo};
use crate::shared::auth::Claims;
use crate::shared::response::GenericResp;

/// Highest score we accept from the game. Anything above is rejected as tampered.
const MAX_SCORE: i64 = 100_000_000;
/// Shortest believable run.
const MIN_RUN_MS: i64 = 2_000;
/// A run still sending checkpoints has its token's expiry pushed back every this many
/// checkpoints (~30 min at one every 15 s), so runs longer than the token's life still save.
const KEEP_ALIVE_EVERY: i32 = 120;

pub(crate) fn ok<T: serde::Serialize>(data: T) -> HttpResponse {
    HttpResponse::Ok().json(GenericResp {
        message: "Ok".to_string(),
        server_message: None,
        data: Some(data),
    })
}

fn fail(mut builder: actix_web::HttpResponseBuilder, msg: &str) -> HttpResponse {
    builder.json(GenericResp::<()> {
        message: msg.to_string(),
        server_message: None,
        data: None,
    })
}

pub(crate) fn bad(msg: &str) -> HttpResponse {
    fail(HttpResponse::BadRequest(), msg)
}

fn not_found(msg: &str) -> HttpResponse {
    fail(HttpResponse::NotFound(), msg)
}

pub(crate) fn db_err(e: sqlx::Error, ctx: &str) -> HttpResponse {
    error!("games: {}: {}", ctx, e);
    fail(HttpResponse::InternalServerError(), "Something went wrong, try again")
}

pub(crate) fn require_admin(claim: &Claims) -> Option<HttpResponse> {
    if claim.role != "ADMIN" {
        return Some(fail(HttpResponse::Forbidden(), "Admin only"));
    }
    None
}

fn new_token() -> (String, String) {
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    let token: String = bytes.iter().map(|b| format!("{:02x}", b)).collect();
    (token.clone(), hash_token(&token))
}

pub(crate) fn hash_token(token: &str) -> String {
    let digest = Sha256::digest(token.as_bytes());
    digest.iter().map(|b| format!("{:02x}", b)).collect()
}

#[get("list")]
pub async fn list_games(pool: Data<PgPool>, _claim: ReqData<Claims>) -> HttpResponse {
    let games = match GamesRepo::list_games(&pool).await {
        Ok(g) => g,
        Err(e) => return db_err(e, "list games"),
    };
    let mut out = Vec::with_capacity(games.len());
    for game in games {
        let live = GamesRepo::live_tournament(&pool, &game.id)
            .await
            .ok()
            .flatten()
            .map(TournamentView::from_row);
        out.push(GameListItem {
            game,
            live_tournament: live,
        });
    }
    ok(out)
}

#[get("detail/{slug}")]
pub async fn game_detail(
    pool: Data<PgPool>,
    path: Path<String>,
    claim: ReqData<Claims>,
) -> HttpResponse {
    load_game_detail(&pool, &path.into_inner(), Some(&claim.user_name)).await
}

/// Public game page (`GET /api/v1/games/detail/{slug}`, no login), so ad visitors can see
/// a game and its tournaments before signing up. Same data as `game_detail` without the
/// visitor's own best score; joining and playing stay behind login.
#[get("detail/{slug}")]
pub async fn public_game_detail(pool: Data<PgPool>, path: Path<String>) -> HttpResponse {
    load_game_detail(&pool, &path.into_inner(), None).await
}

async fn load_game_detail(pool: &PgPool, slug: &str, user_name: Option<&str>) -> HttpResponse {
    let game = match GamesRepo::game_by_slug(pool, slug).await {
        // Signed-out visitors only see games that are switched on.
        Ok(Some(g)) if g.is_active || user_name.is_some() => g,
        Ok(_) => return not_found("Game not found"),
        Err(e) => return db_err(e, "game detail"),
    };
    let media = GamesRepo::media(pool, &game.id).await.unwrap_or_default();
    let tournaments = match GamesRepo::tournaments_for_game(pool, &game.id).await {
        Ok(t) => t.into_iter().map(TournamentView::from_row).collect(),
        Err(e) => return db_err(e, "game tournaments"),
    };
    let my_best_practice = match user_name {
        Some(u) => GamesRepo::best_practice(pool, &game.id, u).await.unwrap_or(0),
        None => 0,
    };
    ok(GameDetail {
        game,
        media,
        tournaments,
        my_best_practice,
    })
}

#[get("tournament/{id}")]
pub async fn tournament_detail(
    pool: Data<PgPool>,
    path: Path<String>,
    claim: ReqData<Claims>,
) -> HttpResponse {
    let id = path.into_inner();
    let t = match GamesRepo::tournament(&pool, &id).await {
        Ok(Some(t)) => t,
        Ok(None) => return not_found("Tournament not found"),
        Err(e) => return db_err(e, "tournament"),
    };
    let game = match GamesRepo::game_by_id(&pool, &t.game_id).await {
        Ok(Some(g)) => g,
        Ok(None) => return not_found("Game not found"),
        Err(e) => return db_err(e, "tournament game"),
    };
    let my_entry = GamesRepo::entry(&pool, &id, &claim.user_name)
        .await
        .unwrap_or(None);
    let my_rank = GamesRepo::rank_of(&pool, &id, &claim.user_name)
        .await
        .unwrap_or(None);
    let attempts_left = match (&my_entry, t.max_attempts) {
        (Some(e), m) if m > 0 => Some((m - e.attempts_used).max(0)),
        _ => None,
    };
    let podium = GamesRepo::leaderboard(&pool, &id, 3)
        .await
        .unwrap_or_default();
    let bears = bears::public_info(&pool, &id, &claim.user_name).await;
    ok(TournamentDetail {
        bears,
        tournament: TournamentView::from_row(t),
        game,
        my_entry,
        my_rank,
        attempts_left,
        podium,
    })
}

#[post("tournament/{id}/join")]
pub async fn join_tournament(
    pool: Data<PgPool>,
    path: Path<String>,
    body: Option<Json<JoinTournamentReq>>,
    claim: ReqData<Claims>,
) -> HttpResponse {
    let id = path.into_inner();
    // Who invited this player, if they came from an invite link. Checked when the entry is
    // created: it must be another player in this tournament.
    let referrer = body
        .and_then(|b| b.into_inner().referrer)
        .map(|r| r.trim().trim_start_matches('@').to_string())
        .filter(|r| !r.is_empty() && r.len() <= 50 && *r != claim.user_name);
    let t = match GamesRepo::tournament(&pool, &id).await {
        Ok(Some(t)) => t,
        Ok(None) => return not_found("Tournament not found"),
        Err(e) => return db_err(e, "join: tournament"),
    };
    match tournament_status(&t, Utc::now()) {
        "UPCOMING" | "LIVE" => {}
        "CANCELLED" => return bad("This tournament was cancelled"),
        _ => return bad("This tournament has ended"),
    }
    match GamesRepo::join(&pool, &t, &claim.user_name, referrer.as_deref()).await {
        Ok(true) => {}
        Ok(false) => return bad("This tournament is full"),
        Err(e) => return db_err(e, "join"),
    }
    match GamesRepo::entry(&pool, &id, &claim.user_name).await {
        Ok(entry) => ok(entry),
        Err(e) => db_err(e, "join: entry"),
    }
}

#[derive(Deserialize)]
pub struct BoardQuery {
    pub limit: Option<i64>,
}

#[get("tournament/{id}/leaderboard")]
pub async fn leaderboard(
    pool: Data<PgPool>,
    path: Path<String>,
    q: Query<BoardQuery>,
    _claim: ReqData<Claims>,
) -> HttpResponse {
    match GamesRepo::leaderboard(&pool, &path.into_inner(), q.limit.unwrap_or(100)).await {
        Ok(rows) => ok(rows),
        Err(e) => db_err(e, "leaderboard"),
    }
}

/// Issues a single-use run token. For a tournament run the player must have joined,
/// the tournament must be live, and one attempt is used now (quitting still counts).
#[post("run/start")]
pub async fn start_run(
    pool: Data<PgPool>,
    body: Json<StartRunReq>,
    claim: ReqData<Claims>,
) -> HttpResponse {
    let game = match GamesRepo::game_by_slug(&pool, &body.slug).await {
        Ok(Some(g)) if g.is_active => g,
        Ok(_) => return not_found("Game not found"),
        Err(e) => return db_err(e, "start: game"),
    };
    let mut tournament_id: Option<String> = None;
    if let Some(tid) = body.tournament_id.as_deref().filter(|s| !s.is_empty()) {
        let t = match GamesRepo::tournament(&pool, tid).await {
            Ok(Some(t)) if t.game_id == game.id => t,
            Ok(_) => return not_found("Tournament not found"),
            Err(e) => return db_err(e, "start: tournament"),
        };
        match tournament_status(&t, Utc::now()) {
            "LIVE" => {}
            "UPCOMING" => return bad("This tournament hasn't started yet"),
            "CANCELLED" => return bad("This tournament was cancelled"),
            _ => return bad("This tournament has ended"),
        }
        match GamesRepo::entry(&pool, tid, &claim.user_name).await {
            Ok(Some(_)) => {}
            Ok(None) => return bad("Join the tournament first"),
            Err(e) => return db_err(e, "start: entry"),
        }
        match GamesRepo::take_attempt(&pool, &t, &claim.user_name).await {
            Ok(true) => {}
            Ok(false) => return bad("You've used all your attempts"),
            Err(e) => return db_err(e, "start: attempt"),
        }
        tournament_id = Some(t.id);
    }
    let run_id = uuid::Uuid::new_v4().to_string();
    let (token, token_hash) = new_token();
    let expires_at = Utc::now() + run_ttl();
    if let Err(e) = GamesRepo::create_run(
        &pool,
        &run_id,
        &game.id,
        &claim.user_name,
        tournament_id.as_deref(),
        &token_hash,
        expires_at,
    )
    .await
    {
        return db_err(e, "start: create run");
    }
    ok(StartRunResp {
        run_id,
        run_token: token,
        build_url: game.build_url,
        expires_at,
        tournament_id,
    })
}

/// Progress report from the game every ~15 s while a run is in play. Checked against the
/// previous one and the server's clock; nothing is written to the database. A run that
/// breaks the rules is flagged and rejected when it's submitted.
#[post("run/{id}/checkpoint")]
pub async fn checkpoint_run(
    pool: Data<PgPool>,
    runs: Data<RunProgressMap>,
    path: Path<String>,
    body: Json<CheckpointReq>,
    claim: ReqData<Claims>,
) -> HttpResponse {
    let run_id = path.into_inner();
    let token_hash = hash_token(&body.run_token);
    // Look up in memory first; the guard is released at the end of this statement.
    let known = runs
        .get(&run_id)
        .map(|p| p.user_name == claim.user_name && p.token_hash == token_hash);
    match known {
        Some(true) => {}
        Some(false) => return fail(HttpResponse::Forbidden(), "Not your run"),
        None => {
            // First checkpoint of this run: verify it once against the database.
            let (game_id, issued_at, tournament_id) =
                match GamesRepo::issued_run(&pool, &run_id, &claim.user_name, &token_hash).await {
                    Ok(Some(r)) => r,
                    Ok(None) => return bad("This run has ended or expired"),
                    Err(e) => return db_err(e, "checkpoint"),
                };
            anticheat::prune(&runs, Utc::now());
            runs.entry(run_id.clone()).or_insert_with(|| {
                let mut p = RunProgress::new(&claim.user_name, &token_hash, &game_id, issued_at);
                p.tournament_id = tournament_id;
                p
            });
        }
    }
    // No `.await` while the entry is held: DashMap locks block the worker thread.
    let (bear_tournament, keep_alive) = match runs.get_mut(&run_id) {
        Some(mut p) => {
            let outcome = p.apply(body.seq, body.distance, body.coins, &body.state, Utc::now());
            let recorded = outcome == anticheat::CheckpointOutcome::Recorded;
            // A bear can only turn up in a clean tournament run, while actually running.
            let eligible = recorded
                && p.flag.is_none()
                && body.seq >= bears::MIN_SEQ
                && body.state == "running";
            // Every so often, push the run token's expiry back so long runs can still be saved.
            let keep_alive = recorded && p.count % KEEP_ALIVE_EVERY == 0;
            (if eligible { p.tournament_id.clone() } else { None }, keep_alive)
        }
        None => (None, false),
    };
    if keep_alive {
        if let Err(e) = GamesRepo::extend_run(&pool, &run_id).await {
            error!("games: extend run {}: {}", run_id, e);
        }
    }
    let bear = match bear_tournament {
        Some(tid) => bears::maybe_offer(&pool, runs.get_ref(), &tid, &run_id, &claim.user_name).await,
        None => None,
    };
    ok(bears::CheckpointResp { bear })
}

#[post("run/{id}/submit")]
pub async fn submit_run(
    pool: Data<PgPool>,
    runs: Data<RunProgressMap>,
    path: Path<String>,
    body: Json<SubmitRunReq>,
    claim: ReqData<Claims>,
) -> HttpResponse {
    let run_id = path.into_inner();
    let score = body.score;
    let duration = body.duration_ms;
    let mut reject_reason: Option<&str> = None;
    if score < 0 || score > MAX_SCORE {
        reject_reason = Some("Score out of range");
    }
    if let Some(d) = duration {
        if d < MIN_RUN_MS {
            reject_reason = Some("Run too short");
        }
    }
    let status = if reject_reason.is_some() { "REJECTED" } else { "SUBMITTED" };
    let duration_i32 = duration.map(|d| d.clamp(0, i32::MAX as i64) as i32);
    let finished = match GamesRepo::finish_run(
        &pool,
        &run_id,
        &claim.user_name,
        &hash_token(&body.run_token),
        score.clamp(0, MAX_SCORE),
        duration_i32,
        status,
    )
    .await
    {
        Ok(Some(f)) => f,
        Ok(None) => return bad("This run has already been submitted or has expired"),
        Err(e) => return db_err(e, "submit"),
    };
    let (game_id, tournament_id, issued_at) = finished;

    // Anti-cheat: flag (never reject) a score that isn't reachable in the time since the run
    // token was issued, or doesn't follow on from the run's checkpoints. Admins review flags.
    let progress = runs.remove(&run_id).map(|(_, p)| p);
    let review = anticheat::review_submit(&game_id, score, duration, issued_at, Utc::now(), progress.as_ref());
    let log_json = progress
        .as_ref()
        .and_then(|p| serde_json::to_string(&p.log).ok())
        .unwrap_or_else(|| "[]".to_string());
    if let Err(e) =
        GamesRepo::set_run_review(&pool, &run_id, review.checkpoints, review.flag.as_deref(), &log_json).await
    {
        error!("games: save run review: {}", e);
    }

    // A run can't be longer than the time since its token was issued (5 s slack).
    if let Some(d) = duration {
        let elapsed_ms = (Utc::now() - issued_at).num_milliseconds();
        if d > elapsed_ms + 5_000 {
            reject_reason = Some("Run time doesn't match");
        }
    }
    if let Some(reason) = reject_reason {
        let _ = sqlx::query("UPDATE game_runs SET status = 'REJECTED' WHERE id = $1")
            .bind(&run_id)
            .execute(pool.get_ref())
            .await;
        return ok(SubmitRunResp {
            score,
            best_score: 0,
            is_new_best: false,
            rank: None,
            counted: false,
            message: reason.to_string(),
        });
    }

    match tournament_id {
        Some(tid) => {
            let t = match GamesRepo::tournament(&pool, &tid).await {
                Ok(Some(t)) => t,
                Ok(None) => return not_found("Tournament not found"),
                Err(e) => return db_err(e, "submit: tournament"),
            };
            let now = Utc::now();
            let counts = !t.is_cancelled
                && issued_at >= t.starts_at
                && issued_at < t.ends_at
                && now < t.ends_at + submit_grace();
            let is_new_best = if counts {
                match GamesRepo::record_score(&pool, &tid, &claim.user_name, score).await {
                    Ok(b) => b,
                    Err(e) => return db_err(e, "submit: record"),
                }
            } else {
                false
            };
            let entry = GamesRepo::entry(&pool, &tid, &claim.user_name)
                .await
                .unwrap_or(None);
            let rank = GamesRepo::rank_of(&pool, &tid, &claim.user_name)
                .await
                .unwrap_or(None);
            ok(SubmitRunResp {
                score,
                best_score: entry.map(|e| e.best_score).unwrap_or(score),
                is_new_best,
                rank,
                counted: counts,
                message: if counts {
                    "Score saved".to_string()
                } else {
                    "The tournament had ended, so this score doesn't count".to_string()
                },
            })
        }
        None => {
            let best = GamesRepo::best_practice(&pool, &game_id, &claim.user_name)
                .await
                .unwrap_or(score);
            ok(SubmitRunResp {
                score,
                best_score: best,
                is_new_best: best == score,
                rank: None,
                counted: true,
                message: "Score saved".to_string(),
            })
        }
    }
}

#[get("activity")]
pub async fn my_activity(pool: Data<PgPool>, claim: ReqData<Claims>) -> HttpResponse {
    let rows = match GamesRepo::activity(&pool, &claim.user_name).await {
        Ok(r) => r,
        Err(e) => return db_err(e, "activity"),
    };
    let now = Utc::now();
    let mut podiums = 0;
    let mut wins = 0;
    let mut best_score = 0;
    let items: Vec<ActivityItem> = rows
        .into_iter()
        .map(|row| {
            let status = if row.is_cancelled {
                "CANCELLED"
            } else if now < row.starts_at {
                "UPCOMING"
            } else if now < row.ends_at {
                "LIVE"
            } else {
                "ENDED"
            };
            if status == "ENDED" {
                if let Some(r) = row.rank {
                    if r <= 3 {
                        podiums += 1;
                    }
                    if r == 1 {
                        wins += 1;
                    }
                }
            }
            best_score = best_score.max(row.best_score);
            ActivityItem {
                row,
                status: status.to_string(),
            }
        })
        .collect();
    ok(ActivityResp {
        tournaments_played: items.len() as i64,
        podiums,
        wins,
        best_score,
        items,
    })
}

// ---------- admin ----------

fn validate_upsert(req: &UpsertTournamentReq) -> Option<&'static str> {
    if req.title.trim().is_empty() || req.title.len() > 100 {
        return Some("Title must be 1 to 100 characters");
    }
    if req.ends_at <= req.starts_at {
        return Some("End time must be after the start time");
    }
    None
}

#[derive(Deserialize)]
pub struct ReviewQuery {
    limit: Option<i64>,
}

/// Admin: the top of a tournament's leaderboard with anti-cheat details for each best run.
#[get("admin/tournaments/{id}/review")]
pub async fn admin_tournament_review(
    pool: Data<PgPool>,
    path: Path<String>,
    q: Query<ReviewQuery>,
    claim: ReqData<Claims>,
) -> HttpResponse {
    if let Some(r) = require_admin(&claim) {
        return r;
    }
    match GamesRepo::admin_review(&pool, &path.into_inner(), q.limit.unwrap_or(10)).await {
        Ok(rows) => ok(rows
            .into_iter()
            .map(|r| {
                let fastest = anticheat::fastest_possible_ms(r.best_score);
                // Runs from before these checks (or older builds) have no stored flag: work out
                // the timing checks now from the times every run records.
                let flag = r.review_flag.clone().or_else(|| {
                    let took = r.took_ms?;
                    let issues = anticheat::timing_issues(r.best_score, took, r.game_ms.map(i64::from));
                    if issues.is_empty() { None } else { Some(issues.join("; ")) }
                });
                ReviewRow {
                    game_ms: r.game_ms,
                    too_fast: r.took_ms.map(|t| t < fastest).unwrap_or(false),
                    fastest_possible_ms: fastest,
                    rank: r.rank,
                    user_name: r.user_name,
                    name: r.name,
                    best_score: r.best_score,
                    attempts_used: r.attempts_used,
                    run_id: r.run_id,
                    took_ms: r.took_ms,
                    checkpoints: r.checkpoints,
                    review_flag: flag,
                    flagged_runs: r.flagged_runs,
                }
            })
            .collect::<Vec<_>>()),
        Err(e) => db_err(e, "admin review"),
    }
}

/// Admin: who invited players to a tournament and how many of those friends played.
#[get("admin/tournaments/{id}/referrals")]
pub async fn admin_tournament_referrals(
    pool: Data<PgPool>,
    path: Path<String>,
    claim: ReqData<Claims>,
) -> HttpResponse {
    if let Some(r) = require_admin(&claim) {
        return r;
    }
    let rows = match GamesRepo::referral_rows(&pool, &path.into_inner()).await {
        Ok(r) => r,
        Err(e) => return db_err(e, "admin referrals"),
    };
    let mut referrers: Vec<Referrer> = Vec::new();
    for r in rows {
        // rows come grouped by referrer
        if referrers.last().map(|x| x.user_name != r.referrer).unwrap_or(true) {
            referrers.push(Referrer {
                user_name: r.referrer.clone(),
                name: r.referrer_name.clone(),
                image: r.referrer_image.clone(),
                rank: r.referrer_rank,
                best_score: r.referrer_best.filter(|_| r.referrer_rank.is_some()),
                joined: 0,
                played: 0,
                new_accounts: 0,
                existing_accounts: 0,
                latest_invite_at: r.joined_at,
                friends: Vec::new(),
            });
        }
        let ref_entry = referrers.last_mut().unwrap();
        let is_new = r.is_new.unwrap_or(false);
        let counts = r.runs > 0;
        ref_entry.joined += 1;
        if counts {
            ref_entry.played += 1;
        }
        if is_new {
            ref_entry.new_accounts += 1;
        } else {
            ref_entry.existing_accounts += 1;
        }
        if r.joined_at > ref_entry.latest_invite_at {
            ref_entry.latest_invite_at = r.joined_at;
        }
        ref_entry.friends.push(ReferredFriend {
            user_name: r.friend,
            name: r.friend_name,
            image: r.friend_image,
            joined_at: r.joined_at,
            runs: r.runs,
            best_score: r.best_score,
            is_new,
            counts,
        });
    }
    referrers.sort_by(|a, b| b.played.cmp(&a.played).then(b.joined.cmp(&a.joined)));
    let summary = ReferralsSummary {
        referrers: referrers.len() as i64,
        joined: referrers.iter().map(|r| r.joined).sum(),
        played: referrers.iter().map(|r| r.played).sum(),
        new_accounts: referrers.iter().map(|r| r.new_accounts).sum(),
    };
    ok(ReferralsResp { summary, referrers })
}

/// Admin: one run with its full checkpoint log.
#[get("admin/runs/{id}")]
pub async fn admin_run_detail(pool: Data<PgPool>, path: Path<String>, claim: ReqData<Claims>) -> HttpResponse {
    if let Some(r) = require_admin(&claim) {
        return r;
    }
    let r = match GamesRepo::run_detail(&pool, &path.into_inner()).await {
        Ok(Some(r)) => r,
        Ok(None) => return not_found("Run not found"),
        Err(e) => return db_err(e, "admin run"),
    };
    let score = r.score.unwrap_or(0);
    let fastest = anticheat::fastest_possible_ms(score);
    let took_ms = r.submitted_at.map(|s| (s - r.issued_at).num_milliseconds());
    let review_flag = r.review_flag.clone().or_else(|| {
        let issues = anticheat::timing_issues(score, took_ms?, r.duration_ms.map(i64::from));
        if issues.is_empty() { None } else { Some(issues.join("; ")) }
    });
    let log = r
        .checkpoint_log
        .as_deref()
        .and_then(|t| serde_json::from_str(t).ok())
        .unwrap_or_else(|| serde_json::json!([]));
    ok(RunDetail {
        too_fast: took_ms.map(|t| t < fastest).unwrap_or(false),
        fastest_possible_ms: fastest,
        took_ms,
        id: r.id,
        user_name: r.user_name,
        tournament_id: r.tournament_id,
        status: r.status,
        score: r.score,
        duration_ms: r.duration_ms,
        issued_at: r.issued_at,
        submitted_at: r.submitted_at,
        checkpoints: r.checkpoints,
        review_flag,
        log,
    })
}

#[get("admin/tournaments")]
pub async fn admin_list_tournaments(pool: Data<PgPool>, claim: ReqData<Claims>) -> HttpResponse {
    if let Some(r) = require_admin(&claim) {
        return r;
    }
    match GamesRepo::all_tournaments(&pool).await {
        Ok(rows) => ok(rows
            .into_iter()
            .map(TournamentView::from_row)
            .collect::<Vec<_>>()),
        Err(e) => db_err(e, "admin list"),
    }
}

#[post("admin/tournaments")]
pub async fn admin_create_tournament(
    pool: Data<PgPool>,
    body: Json<UpsertTournamentReq>,
    claim: ReqData<Claims>,
) -> HttpResponse {
    if let Some(r) = require_admin(&claim) {
        return r;
    }
    if let Some(msg) = validate_upsert(&body) {
        return bad(msg);
    }
    let game = match GamesRepo::game_by_slug(&pool, &body.game_slug).await {
        Ok(Some(g)) => g,
        Ok(None) => return not_found("Game not found"),
        Err(e) => return db_err(e, "admin create: game"),
    };
    let id = uuid::Uuid::new_v4().to_string();
    if let Err(e) =
        GamesRepo::insert_tournament(&pool, &id, &game.id, &body, &claim.user_name).await
    {
        return db_err(e, "admin create");
    }
    match GamesRepo::tournament(&pool, &id).await {
        Ok(Some(t)) => ok(TournamentView::from_row(t)),
        Ok(None) => not_found("Tournament not found"),
        Err(e) => db_err(e, "admin create: read"),
    }
}

#[patch("admin/tournaments/{id}")]
pub async fn admin_update_tournament(
    pool: Data<PgPool>,
    path: Path<String>,
    body: Json<UpsertTournamentReq>,
    claim: ReqData<Claims>,
) -> HttpResponse {
    if let Some(r) = require_admin(&claim) {
        return r;
    }
    if let Some(msg) = validate_upsert(&body) {
        return bad(msg);
    }
    let id = path.into_inner();
    let game = match GamesRepo::game_by_slug(&pool, &body.game_slug).await {
        Ok(Some(g)) => g,
        Ok(None) => return not_found("Game not found"),
        Err(e) => return db_err(e, "admin update: game"),
    };
    match GamesRepo::update_tournament(&pool, &id, &game.id, &body).await {
        Ok(true) => {}
        Ok(false) => return not_found("Tournament not found"),
        Err(e) => return db_err(e, "admin update"),
    }
    match GamesRepo::tournament(&pool, &id).await {
        Ok(Some(t)) => ok(TournamentView::from_row(t)),
        Ok(None) => not_found("Tournament not found"),
        Err(e) => db_err(e, "admin update: read"),
    }
}
