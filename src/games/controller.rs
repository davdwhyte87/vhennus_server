//! Vhennus Games: game catalog, free tournaments, score runs and leaderboards.
use actix_web::web::{Data, Json, Path, Query, ReqData};
use actix_web::{get, patch, post, HttpResponse};
use chrono::Utc;
use log::error;
use rand::RngCore;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use sqlx::PgPool;

use crate::games::models::*;
use crate::games::repository::{run_ttl, submit_grace, GamesRepo};
use crate::shared::auth::Claims;
use crate::shared::response::GenericResp;

/// Highest score we accept from the game. Anything above is rejected as tampered.
const MAX_SCORE: i64 = 100_000_000;
/// Shortest believable run.
const MIN_RUN_MS: i64 = 2_000;

fn ok<T: serde::Serialize>(data: T) -> HttpResponse {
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

fn bad(msg: &str) -> HttpResponse {
    fail(HttpResponse::BadRequest(), msg)
}

fn not_found(msg: &str) -> HttpResponse {
    fail(HttpResponse::NotFound(), msg)
}

fn db_err(e: sqlx::Error, ctx: &str) -> HttpResponse {
    error!("games: {}: {}", ctx, e);
    fail(HttpResponse::InternalServerError(), "Something went wrong, try again")
}

fn require_admin(claim: &Claims) -> Option<HttpResponse> {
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

fn hash_token(token: &str) -> String {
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
    let game = match GamesRepo::game_by_slug(&pool, &path.into_inner()).await {
        Ok(Some(g)) => g,
        Ok(None) => return not_found("Game not found"),
        Err(e) => return db_err(e, "game detail"),
    };
    let media = GamesRepo::media(&pool, &game.id).await.unwrap_or_default();
    let tournaments = match GamesRepo::tournaments_for_game(&pool, &game.id).await {
        Ok(t) => t.into_iter().map(TournamentView::from_row).collect(),
        Err(e) => return db_err(e, "game tournaments"),
    };
    let my_best_practice = GamesRepo::best_practice(&pool, &game.id, &claim.user_name)
        .await
        .unwrap_or(0);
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
    ok(TournamentDetail {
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
    claim: ReqData<Claims>,
) -> HttpResponse {
    let id = path.into_inner();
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
    match GamesRepo::join(&pool, &t, &claim.user_name).await {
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

#[post("run/{id}/submit")]
pub async fn submit_run(
    pool: Data<PgPool>,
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
