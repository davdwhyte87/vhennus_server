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
