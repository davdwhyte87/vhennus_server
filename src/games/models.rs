use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize, Clone, sqlx::FromRow)]
pub struct Game {
    pub id: String,
    pub slug: String,
    pub title: String,
    pub genre: String,
    pub description: String,
    pub cover_url: String,
    pub banner_url: String,
    pub build_url: String,
    pub is_active: bool,
    pub position: i32,
}

#[derive(Debug, Serialize, Deserialize, Clone, sqlx::FromRow)]
pub struct GameMedia {
    pub id: String,
    pub url: String,
    pub position: i32,
}

#[derive(Debug, Serialize, Deserialize, Clone, sqlx::FromRow)]
pub struct TournamentRow {
    pub id: String,
    pub game_id: String,
    pub title: String,
    pub description: String,
    pub banner_url: String,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub max_attempts: i32,
    pub max_players: i32,
    pub is_cancelled: bool,
    pub created_by: String,
    pub created_at: DateTime<Utc>,
    pub player_count: i64,
}

#[derive(Debug, Serialize, Clone)]
pub struct TournamentView {
    #[serde(flatten)]
    pub row: TournamentRow,
    /// UPCOMING | LIVE | ENDED | CANCELLED
    pub status: String,
}

impl TournamentView {
    pub fn from_row(row: TournamentRow) -> Self {
        let status = tournament_status(&row, Utc::now()).to_string();
        TournamentView { row, status }
    }
}

pub fn tournament_status(t: &TournamentRow, now: DateTime<Utc>) -> &'static str {
    if t.is_cancelled {
        "CANCELLED"
    } else if now < t.starts_at {
        "UPCOMING"
    } else if now < t.ends_at {
        "LIVE"
    } else {
        "ENDED"
    }
}

#[derive(Debug, Serialize, Deserialize, Clone, sqlx::FromRow)]
pub struct EntryRow {
    pub tournament_id: String,
    pub user_name: String,
    pub best_score: i64,
    pub best_at: Option<DateTime<Utc>>,
    pub attempts_used: i32,
    pub joined_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, Deserialize, Clone, sqlx::FromRow)]
pub struct LeaderboardRow {
    pub rank: i64,
    pub user_name: String,
    pub name: Option<String>,
    pub image: Option<String>,
    pub best_score: i64,
    pub attempts_used: i32,
    pub best_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Serialize)]
pub struct GameListItem {
    #[serde(flatten)]
    pub game: Game,
    pub live_tournament: Option<TournamentView>,
}

#[derive(Debug, Serialize)]
pub struct GameDetail {
    pub game: Game,
    pub media: Vec<GameMedia>,
    pub tournaments: Vec<TournamentView>,
    pub my_best_practice: i64,
}

#[derive(Debug, Serialize)]
pub struct TournamentDetail {
    pub tournament: TournamentView,
    pub game: Game,
    pub my_entry: Option<EntryRow>,
    pub my_rank: Option<i64>,
    pub attempts_left: Option<i32>,
    pub podium: Vec<LeaderboardRow>,
    /// Blue teddy bears in this tournament, if it has any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bears: Option<crate::games::bears::BearInfo>,
}

#[derive(Debug, Deserialize)]
pub struct StartRunReq {
    pub slug: String,
    pub tournament_id: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct StartRunResp {
    pub run_id: String,
    pub run_token: String,
    pub build_url: String,
    pub expires_at: DateTime<Utc>,
    pub tournament_id: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct SubmitRunReq {
    pub run_token: String,
    pub score: i64,
    pub duration_ms: Option<i64>,
}

/// Body of a join request. `ref`: the username from the invite link the player came from.
#[derive(Debug, Deserialize, Default)]
pub struct JoinTournamentReq {
    #[serde(rename = "ref", default)]
    pub referrer: Option<String>,
}

/// One referred player and their referrer (admin referrals).
#[derive(Debug, sqlx::FromRow)]
pub struct ReferralRowDb {
    pub referrer: String,
    pub referrer_name: Option<String>,
    pub referrer_image: Option<String>,
    pub referrer_rank: Option<i64>,
    pub referrer_best: Option<i64>,
    pub friend: String,
    pub friend_name: Option<String>,
    pub friend_image: Option<String>,
    pub joined_at: DateTime<Utc>,
    pub runs: i64,
    pub best_score: Option<i64>,
    pub is_new: Option<bool>,
}

#[derive(Debug, Serialize)]
pub struct ReferredFriend {
    pub user_name: String,
    pub name: Option<String>,
    pub image: Option<String>,
    pub joined_at: DateTime<Utc>,
    pub runs: i64,
    pub best_score: Option<i64>,
    /// Account created within 3 days before joining.
    pub is_new: bool,
    /// Played at least one run: the referral counts.
    pub counts: bool,
}

#[derive(Debug, Serialize)]
pub struct Referrer {
    pub user_name: String,
    pub name: Option<String>,
    pub image: Option<String>,
    /// The referrer's own place in the tournament (None until they have a score).
    pub rank: Option<i64>,
    pub best_score: Option<i64>,
    pub joined: i64,
    pub played: i64,
    pub new_accounts: i64,
    pub existing_accounts: i64,
    pub latest_invite_at: DateTime<Utc>,
    pub friends: Vec<ReferredFriend>,
}

#[derive(Debug, Serialize)]
pub struct ReferralsSummary {
    pub referrers: i64,
    pub joined: i64,
    pub played: i64,
    pub new_accounts: i64,
}

#[derive(Debug, Serialize)]
pub struct ReferralsResp {
    pub summary: ReferralsSummary,
    /// Sorted by friends who played, then friends who joined.
    pub referrers: Vec<Referrer>,
}

/// A leaderboard place with its best run's anti-cheat details (admin review).
#[derive(Debug, sqlx::FromRow)]
pub struct ReviewRowDb {
    pub rank: i64,
    pub user_name: String,
    pub name: Option<String>,
    pub best_score: i64,
    pub attempts_used: i32,
    pub run_id: Option<String>,
    pub took_ms: Option<i64>,
    pub game_ms: Option<i32>,
    pub checkpoints: Option<i32>,
    pub review_flag: Option<String>,
    pub flagged_runs: i64,
}

#[derive(Debug, Serialize)]
pub struct ReviewRow {
    pub rank: i64,
    pub user_name: String,
    pub name: Option<String>,
    pub best_score: i64,
    pub attempts_used: i32,
    /// The run that set the best score (None for scores saved before run tracking).
    pub run_id: Option<String>,
    /// Server-clock time from run start to submit.
    pub took_ms: Option<i64>,
    /// Run time reported by the game (should match took_ms within seconds).
    pub game_ms: Option<i32>,
    /// Shortest time in which this score can honestly be reached.
    pub fastest_possible_ms: i64,
    /// The run took less time than the game allows for this score.
    pub too_fast: bool,
    pub checkpoints: Option<i32>,
    pub review_flag: Option<String>,
    /// How many of this player's runs in the tournament were flagged.
    pub flagged_runs: i64,
}

#[derive(Debug, sqlx::FromRow)]
pub struct RunDetailDb {
    pub id: String,
    pub user_name: String,
    pub tournament_id: Option<String>,
    pub status: String,
    pub score: Option<i64>,
    pub duration_ms: Option<i32>,
    pub issued_at: DateTime<Utc>,
    pub submitted_at: Option<DateTime<Utc>>,
    pub checkpoints: i32,
    pub review_flag: Option<String>,
    pub checkpoint_log: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct RunDetail {
    pub id: String,
    pub user_name: String,
    pub tournament_id: Option<String>,
    pub status: String,
    pub score: Option<i64>,
    /// Run time reported by the game.
    pub duration_ms: Option<i32>,
    pub issued_at: DateTime<Utc>,
    pub submitted_at: Option<DateTime<Utc>>,
    /// Server-clock time from run start to submit.
    pub took_ms: Option<i64>,
    pub fastest_possible_ms: i64,
    pub too_fast: bool,
    pub checkpoints: i32,
    pub review_flag: Option<String>,
    /// One entry per checkpoint: seq, at_ms, distance, coins, state, note.
    pub log: serde_json::Value,
}

/// Progress the game reports every ~15 s while a run is in play (anti-cheat).
#[derive(Debug, Deserialize)]
pub struct CheckpointReq {
    pub run_token: String,
    /// 1, 2, 3… for each checkpoint of the run.
    pub seq: i64,
    /// Metres run so far (the score).
    pub distance: f64,
    #[serde(default)]
    pub coins: i64,
    /// "running", "paused" or "revive" (informational).
    #[serde(default)]
    pub state: String,
}

#[derive(Debug, Serialize)]
pub struct SubmitRunResp {
    pub score: i64,
    pub best_score: i64,
    pub is_new_best: bool,
    pub rank: Option<i64>,
    pub counted: bool,
    pub message: String,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct ActivityRow {
    pub tournament_id: String,
    pub title: String,
    pub game_slug: String,
    pub game_title: String,
    pub cover_url: String,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub is_cancelled: bool,
    pub best_score: i64,
    pub attempts_used: i32,
    pub rank: Option<i64>,
    pub player_count: i64,
}

#[derive(Debug, Serialize)]
pub struct ActivityItem {
    #[serde(flatten)]
    pub row: ActivityRow,
    pub status: String,
}

#[derive(Debug, Serialize)]
pub struct ActivityResp {
    pub tournaments_played: i64,
    pub podiums: i64,
    pub wins: i64,
    pub best_score: i64,
    pub items: Vec<ActivityItem>,
}

#[derive(Debug, Deserialize)]
pub struct UpsertTournamentReq {
    pub game_slug: String,
    pub title: String,
    pub description: Option<String>,
    pub banner_url: Option<String>,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub max_attempts: Option<i32>,
    pub max_players: Option<i32>,
    pub is_cancelled: Option<bool>,
}
