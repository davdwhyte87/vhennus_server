use chrono::{DateTime, Duration, Utc};
use sqlx::PgPool;

use crate::games::models::*;

/// Shared SELECT for tournaments with their entry count.
const T_SELECT: &str = "SELECT t.id, t.game_id, t.title, t.description, t.banner_url, t.starts_at, t.ends_at,
        t.max_attempts, t.max_players, t.is_cancelled, t.created_by, t.created_at,
        (SELECT COUNT(*) FROM tournament_entries e WHERE e.tournament_id = t.id) AS player_count
     FROM tournaments t";

/// Ranked leaderboard: only players who have posted a score. Ties go to whoever got there first.
const BOARD_SELECT: &str = "SELECT RANK() OVER (ORDER BY e.best_score DESC, e.best_at ASC) AS rank,
        e.user_name, p.name, p.image, e.best_score, e.attempts_used, e.best_at
     FROM tournament_entries e
     LEFT JOIN profiles p ON p.user_name = e.user_name
     WHERE e.tournament_id = $1 AND e.best_at IS NOT NULL";

pub struct GamesRepo;

impl GamesRepo {
    pub async fn list_games(pool: &PgPool) -> Result<Vec<Game>, sqlx::Error> {
        sqlx::query_as::<_, Game>(
            "SELECT id, slug, title, genre, description, cover_url, banner_url, build_url, is_active, position
             FROM games WHERE is_active = TRUE ORDER BY position, title",
        )
        .fetch_all(pool)
        .await
    }

    pub async fn game_by_slug(pool: &PgPool, slug: &str) -> Result<Option<Game>, sqlx::Error> {
        sqlx::query_as::<_, Game>(
            "SELECT id, slug, title, genre, description, cover_url, banner_url, build_url, is_active, position
             FROM games WHERE slug = $1",
        )
        .bind(slug)
        .fetch_optional(pool)
        .await
    }

    pub async fn game_by_id(pool: &PgPool, id: &str) -> Result<Option<Game>, sqlx::Error> {
        sqlx::query_as::<_, Game>(
            "SELECT id, slug, title, genre, description, cover_url, banner_url, build_url, is_active, position
             FROM games WHERE id = $1",
        )
        .bind(id)
        .fetch_optional(pool)
        .await
    }

    pub async fn media(pool: &PgPool, game_id: &str) -> Result<Vec<GameMedia>, sqlx::Error> {
        sqlx::query_as::<_, GameMedia>(
            "SELECT id, url, position FROM game_media WHERE game_id = $1 ORDER BY position",
        )
        .bind(game_id)
        .fetch_all(pool)
        .await
    }

    /// Live and upcoming first (soonest first), then the 10 most recent ended ones.
    pub async fn tournaments_for_game(
        pool: &PgPool,
        game_id: &str,
    ) -> Result<Vec<TournamentRow>, sqlx::Error> {
        let mut active = sqlx::query_as::<_, TournamentRow>(&format!(
            "{T_SELECT} WHERE t.game_id = $1 AND t.is_cancelled = FALSE AND t.ends_at > NOW()
             ORDER BY t.starts_at ASC"
        ))
        .bind(game_id)
        .fetch_all(pool)
        .await?;
        let past = sqlx::query_as::<_, TournamentRow>(&format!(
            "{T_SELECT} WHERE t.game_id = $1 AND t.is_cancelled = FALSE AND t.ends_at <= NOW()
             ORDER BY t.ends_at DESC LIMIT 10"
        ))
        .bind(game_id)
        .fetch_all(pool)
        .await?;
        active.extend(past);
        Ok(active)
    }

    pub async fn live_tournament(
        pool: &PgPool,
        game_id: &str,
    ) -> Result<Option<TournamentRow>, sqlx::Error> {
        sqlx::query_as::<_, TournamentRow>(&format!(
            "{T_SELECT} WHERE t.game_id = $1 AND t.is_cancelled = FALSE
               AND t.starts_at <= NOW() AND t.ends_at > NOW()
             ORDER BY t.ends_at ASC LIMIT 1"
        ))
        .bind(game_id)
        .fetch_optional(pool)
        .await
    }

    pub async fn tournament(pool: &PgPool, id: &str) -> Result<Option<TournamentRow>, sqlx::Error> {
        sqlx::query_as::<_, TournamentRow>(&format!("{T_SELECT} WHERE t.id = $1"))
            .bind(id)
            .fetch_optional(pool)
            .await
    }

    pub async fn all_tournaments(pool: &PgPool) -> Result<Vec<TournamentRow>, sqlx::Error> {
        sqlx::query_as::<_, TournamentRow>(&format!(
            "{T_SELECT} ORDER BY t.starts_at DESC LIMIT 200"
        ))
        .fetch_all(pool)
        .await
    }

    pub async fn entry(
        pool: &PgPool,
        tournament_id: &str,
        user_name: &str,
    ) -> Result<Option<EntryRow>, sqlx::Error> {
        sqlx::query_as::<_, EntryRow>(
            "SELECT tournament_id, user_name, best_score, best_at, attempts_used, joined_at
             FROM tournament_entries WHERE tournament_id = $1 AND user_name = $2",
        )
        .bind(tournament_id)
        .bind(user_name)
        .fetch_optional(pool)
        .await
    }

    /// Joins unless the tournament is full. Returns false when full.
    /// The tournament row is locked while counting, so simultaneous joins can't overfill it.
    /// `referred_by`: who invited this player (from an invite link). It is saved only when this
    /// call creates the entry, the referrer is a different player who has joined the same
    /// tournament; otherwise the player joins with no referrer.
    pub async fn join(
        pool: &PgPool,
        t: &TournamentRow,
        user_name: &str,
        referred_by: Option<&str>,
    ) -> Result<bool, sqlx::Error> {
        let mut tx = pool.begin().await?;
        sqlx::query("SELECT id FROM tournaments WHERE id = $1 FOR UPDATE")
            .bind(&t.id)
            .execute(&mut *tx)
            .await?;
        let res = sqlx::query(
            "INSERT INTO tournament_entries (tournament_id, user_name, referred_by, referred_at)
             SELECT $1, $2, r.ref, CASE WHEN r.ref IS NULL THEN NULL ELSE NOW() END
             FROM (SELECT (SELECT e.user_name FROM tournament_entries e
                           WHERE e.tournament_id = $1 AND e.user_name = $4 AND $4 <> $2) AS ref) r
             WHERE $3 = 0 OR (SELECT COUNT(*) FROM tournament_entries WHERE tournament_id = $1) < $3
             ON CONFLICT DO NOTHING",
        )
        .bind(&t.id)
        .bind(user_name)
        .bind(t.max_players)
        .bind(referred_by)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        if res.rows_affected() == 1 {
            return Ok(true);
        }
        // Already joined counts as success.
        Ok(Self::entry(pool, &t.id, user_name).await?.is_some())
    }

    pub async fn leaderboard(
        pool: &PgPool,
        tournament_id: &str,
        limit: i64,
    ) -> Result<Vec<LeaderboardRow>, sqlx::Error> {
        sqlx::query_as::<_, LeaderboardRow>(&format!(
            "{BOARD_SELECT} ORDER BY e.best_score DESC, e.best_at ASC LIMIT $2"
        ))
        .bind(tournament_id)
        .bind(limit.clamp(1, 500))
        .fetch_all(pool)
        .await
    }

    pub async fn rank_of(
        pool: &PgPool,
        tournament_id: &str,
        user_name: &str,
    ) -> Result<Option<i64>, sqlx::Error> {
        let row: Option<(i64,)> = sqlx::query_as(&format!(
            "SELECT rank FROM ({BOARD_SELECT}) b WHERE b.user_name = $2"
        ))
        .bind(tournament_id)
        .bind(user_name)
        .fetch_optional(pool)
        .await?;
        Ok(row.map(|r| r.0))
    }

    /// Takes one attempt atomically. Returns false when the attempt limit is used up.
    pub async fn take_attempt(
        pool: &PgPool,
        t: &TournamentRow,
        user_name: &str,
    ) -> Result<bool, sqlx::Error> {
        let res = sqlx::query(
            "UPDATE tournament_entries SET attempts_used = attempts_used + 1
             WHERE tournament_id = $1 AND user_name = $2 AND ($3 = 0 OR attempts_used < $3)",
        )
        .bind(&t.id)
        .bind(user_name)
        .bind(t.max_attempts)
        .execute(pool)
        .await?;
        Ok(res.rows_affected() == 1)
    }

    pub async fn create_run(
        pool: &PgPool,
        id: &str,
        game_id: &str,
        user_name: &str,
        tournament_id: Option<&str>,
        token_hash: &str,
        expires_at: DateTime<Utc>,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "INSERT INTO game_runs (id, game_id, user_name, tournament_id, token_hash, expires_at)
             VALUES ($1,$2,$3,$4,$5,$6)",
        )
        .bind(id)
        .bind(game_id)
        .bind(user_name)
        .bind(tournament_id)
        .bind(token_hash)
        .bind(expires_at)
        .execute(pool)
        .await?;
        Ok(())
    }

    /// Marks an ISSUED run as finished. Returns (game_id, tournament_id, issued_at) when the
    /// token matched an open run of this user, None otherwise (wrong token, reused, expired).
    /// A run that is still in play (token issued, not submitted, not expired): its game and
    /// when it was issued. Used once per run, on its first checkpoint.
    pub async fn issued_run(
        pool: &PgPool,
        run_id: &str,
        user_name: &str,
        token_hash: &str,
    ) -> Result<Option<(String, DateTime<Utc>, Option<String>)>, sqlx::Error> {
        sqlx::query_as::<_, (String, DateTime<Utc>, Option<String>)>(
            "SELECT game_id, issued_at, tournament_id FROM game_runs
             WHERE id = $1 AND user_name = $2 AND token_hash = $3
               AND status = 'ISSUED' AND expires_at > NOW()",
        )
        .bind(run_id)
        .bind(user_name)
        .bind(token_hash)
        .fetch_optional(pool)
        .await
    }

    /// Saves the anti-cheat result and checkpoint log (JSON text) for a submitted run.
    pub async fn set_run_review(
        pool: &PgPool,
        run_id: &str,
        checkpoints: i32,
        review_flag: Option<&str>,
        checkpoint_log: &str,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE game_runs SET checkpoints = $2, review_flag = $3, checkpoint_log = $4::jsonb WHERE id = $1",
        )
        .bind(run_id)
        .bind(checkpoints)
        .bind(review_flag)
        .bind(checkpoint_log)
        .execute(pool)
        .await?;
        Ok(())
    }

    /// Every player who joined a tournament through an invite, with their referrer's details
    /// (admin referrals view). "New to Vhennus" = account created within 3 days before joining,
    /// the same window an invite is remembered for.
    pub async fn referral_rows(pool: &PgPool, tournament_id: &str) -> Result<Vec<ReferralRowDb>, sqlx::Error> {
        sqlx::query_as::<_, ReferralRowDb>(&format!(
            "WITH board AS ({BOARD_SELECT}),
             runs AS (
                SELECT user_name, COUNT(*) AS n FROM game_runs
                WHERE tournament_id = $1 AND status = 'SUBMITTED' GROUP BY user_name
             )
             SELECT e.referred_by AS referrer, rp.name AS referrer_name, rp.image AS referrer_image,
                    rb.rank AS referrer_rank, re.best_score AS referrer_best,
                    e.user_name AS friend, fp.name AS friend_name, fp.image AS friend_image,
                    e.joined_at, COALESCE(runs.n, 0) AS runs,
                    CASE WHEN e.best_at IS NULL THEN NULL ELSE e.best_score END AS best_score,
                    (fp.created_at >= (e.joined_at - INTERVAL '3 days')::timestamp) AS is_new
             FROM tournament_entries e
             LEFT JOIN profiles fp ON fp.user_name = e.user_name
             LEFT JOIN profiles rp ON rp.user_name = e.referred_by
             LEFT JOIN tournament_entries re ON re.tournament_id = e.tournament_id AND re.user_name = e.referred_by
             LEFT JOIN board rb ON rb.user_name = e.referred_by
             LEFT JOIN runs ON runs.user_name = e.user_name
             WHERE e.tournament_id = $1 AND e.referred_by IS NOT NULL
             ORDER BY e.referred_by, e.joined_at"
        ))
        .bind(tournament_id)
        .fetch_all(pool)
        .await
    }

    /// Top of a tournament's leaderboard with each player's best run (admin review).
    pub async fn admin_review(
        pool: &PgPool,
        tournament_id: &str,
        limit: i64,
    ) -> Result<Vec<ReviewRowDb>, sqlx::Error> {
        sqlx::query_as::<_, ReviewRowDb>(&format!(
            "WITH board AS ({BOARD_SELECT} ORDER BY e.best_score DESC, e.best_at ASC LIMIT $2),
             best AS (
                SELECT DISTINCT ON (r.user_name) r.user_name, r.id, r.checkpoints, r.review_flag,
                       r.duration_ms AS game_ms,
                       (EXTRACT(EPOCH FROM (r.submitted_at - r.issued_at)) * 1000)::BIGINT AS took_ms
                FROM game_runs r
                WHERE r.tournament_id = $1 AND r.status = 'SUBMITTED'
                ORDER BY r.user_name, r.score DESC, r.submitted_at ASC
             ),
             flagged AS (
                SELECT user_name, COUNT(*) AS n FROM game_runs
                WHERE tournament_id = $1 AND review_flag IS NOT NULL GROUP BY user_name
             )
             SELECT b.rank, b.user_name, b.name, b.best_score, b.attempts_used,
                    best.id AS run_id, best.took_ms, best.game_ms, best.checkpoints, best.review_flag,
                    COALESCE(f.n, 0) AS flagged_runs
             FROM board b
             LEFT JOIN best ON best.user_name = b.user_name
             LEFT JOIN flagged f ON f.user_name = b.user_name
             ORDER BY b.rank, b.user_name"
        ))
        .bind(tournament_id)
        .bind(limit.clamp(1, 100))
        .fetch_all(pool)
        .await
    }

    pub async fn run_detail(pool: &PgPool, run_id: &str) -> Result<Option<RunDetailDb>, sqlx::Error> {
        sqlx::query_as::<_, RunDetailDb>(
            "SELECT id, user_name, tournament_id, status, score, duration_ms, issued_at, submitted_at,
                    checkpoints, review_flag, checkpoint_log::text AS checkpoint_log
             FROM game_runs WHERE id = $1",
        )
        .bind(run_id)
        .fetch_optional(pool)
        .await
    }

    /// Keeps a run that is still in play alive: its token now expires `run_ttl()` from now,
    /// but never more than `max_run()` after it was issued.
    pub async fn extend_run(pool: &PgPool, run_id: &str) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE game_runs
             SET expires_at = LEAST(NOW() + make_interval(secs => $2), issued_at + make_interval(secs => $3))
             WHERE id = $1 AND status = 'ISSUED' AND expires_at > NOW()",
        )
        .bind(run_id)
        .bind(run_ttl().num_seconds() as f64)
        .bind(max_run().num_seconds() as f64)
        .execute(pool)
        .await?;
        Ok(())
    }

    pub async fn finish_run(
        pool: &PgPool,
        run_id: &str,
        user_name: &str,
        token_hash: &str,
        score: i64,
        duration_ms: Option<i32>,
        status: &str,
    ) -> Result<Option<(String, Option<String>, DateTime<Utc>)>, sqlx::Error> {
        sqlx::query_as::<_, (String, Option<String>, DateTime<Utc>)>(
            "UPDATE game_runs SET status = $5, score = $4, duration_ms = $6, submitted_at = NOW()
             WHERE id = $1 AND user_name = $2 AND token_hash = $3
               AND status = 'ISSUED' AND expires_at > NOW()
             RETURNING game_id, tournament_id, issued_at",
        )
        .bind(run_id)
        .bind(user_name)
        .bind(token_hash)
        .bind(score)
        .bind(status)
        .bind(duration_ms)
        .fetch_optional(pool)
        .await
    }

    /// Raises the entry's best score if this one is higher. Returns true when it was a new best.
    pub async fn record_score(
        pool: &PgPool,
        tournament_id: &str,
        user_name: &str,
        score: i64,
    ) -> Result<bool, sqlx::Error> {
        let res = sqlx::query(
            "UPDATE tournament_entries SET best_score = $3, best_at = NOW()
             WHERE tournament_id = $1 AND user_name = $2 AND (best_at IS NULL OR best_score < $3)",
        )
        .bind(tournament_id)
        .bind(user_name)
        .bind(score)
        .execute(pool)
        .await?;
        Ok(res.rows_affected() == 1)
    }

    pub async fn best_practice(
        pool: &PgPool,
        game_id: &str,
        user_name: &str,
    ) -> Result<i64, sqlx::Error> {
        let row: (Option<i64>,) = sqlx::query_as(
            "SELECT MAX(score) FROM game_runs
             WHERE game_id = $1 AND user_name = $2 AND status = 'SUBMITTED'",
        )
        .bind(game_id)
        .bind(user_name)
        .fetch_one(pool)
        .await?;
        Ok(row.0.unwrap_or(0))
    }

    pub async fn activity(pool: &PgPool, user_name: &str) -> Result<Vec<ActivityRow>, sqlx::Error> {
        sqlx::query_as::<_, ActivityRow>(
            "SELECT t.id AS tournament_id, t.title, g.slug AS game_slug, g.title AS game_title,
                    g.cover_url, t.starts_at, t.ends_at, t.is_cancelled,
                    e.best_score, e.attempts_used,
                    (SELECT r.rank FROM (
                        SELECT x.user_name, RANK() OVER (ORDER BY x.best_score DESC, x.best_at ASC) AS rank
                        FROM tournament_entries x
                        WHERE x.tournament_id = t.id AND x.best_at IS NOT NULL) r
                     WHERE r.user_name = e.user_name) AS rank,
                    (SELECT COUNT(*) FROM tournament_entries c WHERE c.tournament_id = t.id) AS player_count
             FROM tournament_entries e
             JOIN tournaments t ON t.id = e.tournament_id
             JOIN games g ON g.id = t.game_id
             WHERE e.user_name = $1
             ORDER BY t.starts_at DESC
             LIMIT 100",
        )
        .bind(user_name)
        .fetch_all(pool)
        .await
    }

    pub async fn insert_tournament(
        pool: &PgPool,
        id: &str,
        game_id: &str,
        req: &UpsertTournamentReq,
        created_by: &str,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "INSERT INTO tournaments (id, game_id, title, description, banner_url, starts_at, ends_at,
                                      max_attempts, max_players, created_by)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)",
        )
        .bind(id)
        .bind(game_id)
        .bind(req.title.trim())
        .bind(req.description.clone().unwrap_or_default())
        .bind(req.banner_url.clone().unwrap_or_default())
        .bind(req.starts_at)
        .bind(req.ends_at)
        .bind(req.max_attempts.unwrap_or(0).max(0))
        .bind(req.max_players.unwrap_or(0).max(0))
        .bind(created_by)
        .execute(pool)
        .await?;
        Ok(())
    }

    pub async fn update_tournament(
        pool: &PgPool,
        id: &str,
        game_id: &str,
        req: &UpsertTournamentReq,
    ) -> Result<bool, sqlx::Error> {
        let res = sqlx::query(
            "UPDATE tournaments SET game_id = $2, title = $3, description = $4, banner_url = $5,
                    starts_at = $6, ends_at = $7, max_attempts = $8, max_players = $9,
                    is_cancelled = $10
             WHERE id = $1",
        )
        .bind(id)
        .bind(game_id)
        .bind(req.title.trim())
        .bind(req.description.clone().unwrap_or_default())
        .bind(req.banner_url.clone().unwrap_or_default())
        .bind(req.starts_at)
        .bind(req.ends_at)
        .bind(req.max_attempts.unwrap_or(0).max(0))
        .bind(req.max_players.unwrap_or(0).max(0))
        .bind(req.is_cancelled.unwrap_or(false))
        .execute(pool)
        .await?;
        Ok(res.rows_affected() == 1)
    }
}

/// How long a run token stays valid without checkpoints. While the game keeps sending
/// checkpoints the expiry is pushed back (see `extend_run`), up to `max_run()`.
pub fn run_ttl() -> Duration {
    Duration::hours(2)
}

/// The longest a single run can last and still be saved, however long it keeps checkpointing.
pub fn max_run() -> Duration {
    Duration::hours(12)
}

/// A run issued before the end may still be submitted for this long after it.
pub fn submit_grace() -> Duration {
    Duration::minutes(15)
}
