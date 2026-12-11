//! Golden Rush anti-cheat.
//!
//! The game can't move the runner faster than its speed curve, so the server's own clock
//! limits how far a real run can get. Two checks use that:
//! - every submitted score is compared with the time since its run token was issued;
//! - while playing, the game sends a checkpoint (distance so far) every ~15 s. The latest one
//!   is kept in memory (no database writes) and each new one must be reachable from the last.
//!
//! Nothing is rejected automatically: a run that breaks a rule still counts but is flagged,
//! and its checkpoint log is saved so an admin can review the top places.
//!
//! The speed numbers below are copied from the game (PlayerRunController in the Unity scene).
//! If the game's speed is retuned, update them here too.
use std::sync::Arc;

use chrono::{DateTime, Duration, Utc};
use dashmap::DashMap;
use serde::Serialize;

pub const GOLDEN_RUSH_GAME_ID: &str = "game-golden-rush";

const START_SPEED: f64 = 9.0; // m/s at the start of a run
const RAMP_DELAY_S: f64 = 15.0; // seconds before the speed starts rising
const RAMP_ACCEL: f64 = 0.217; // m/s per second, up to MID_SPEED
const MID_SPEED: f64 = 22.0;
const LATE_ACCEL: f64 = 0.02; // m/s per second, up to LATE_SPEED
const LATE_SPEED: f64 = 26.0;
const OVERTIME_ACCEL: f64 = 0.015; // m/s per second, up to TOP_SPEED (long runs keep speeding up)
const TOP_SPEED: f64 = 36.0;
/// The fastest the runner ever moves: Lightning Dash is capped at 34 m/s, but late in a long run
/// the normal speed (up to TOP_SPEED) is faster than that.
const DASH_SPEED: f64 = 36.0;

/// Room for Lightning Dash bursts, network delay and rounding. Generous on purpose:
/// rejecting a real run is worse than letting a borderline one through.
const TOTAL_SLACK: f64 = 1.15;
const FLAT_SLACK_M: f64 = 600.0;
const STEP_SLACK: f64 = 1.10;
const STEP_FLAT_M: f64 = 40.0;

/// The game sends a checkpoint about this often.
pub const CHECKPOINT_EVERY_MS: i64 = 15_000;
/// Checkpoints closer together than this are ignored (stops spamming the server).
pub const MIN_CHECKPOINT_GAP_MS: i64 = 5_000;
/// Runs longer than this should have sent checkpoints.
const EXPECT_CHECKPOINTS_AFTER_MS: i64 = 45_000;
/// Most log lines kept per run (~10 hours of play).
const MAX_LOG: usize = 2_500;

/// Furthest the runner can get in `ms` milliseconds without dashing.
pub fn max_distance(ms: i64) -> f64 {
    let mut left = ms.max(0) as f64 / 1000.0;
    let mut d = 0.0;

    let p1 = left.min(RAMP_DELAY_S);
    d += START_SPEED * p1;
    left -= p1;
    if left <= 0.0 {
        return d;
    }
    let p2 = left.min((MID_SPEED - START_SPEED) / RAMP_ACCEL);
    d += START_SPEED * p2 + 0.5 * RAMP_ACCEL * p2 * p2;
    left -= p2;
    if left <= 0.0 {
        return d;
    }
    let p3 = left.min((LATE_SPEED - MID_SPEED) / LATE_ACCEL);
    d += MID_SPEED * p3 + 0.5 * LATE_ACCEL * p3 * p3;
    left -= p3;
    if left <= 0.0 {
        return d;
    }
    let p4 = left.min((TOP_SPEED - LATE_SPEED) / OVERTIME_ACCEL);
    d += LATE_SPEED * p4 + 0.5 * OVERTIME_ACCEL * p4 * p4;
    left -= p4;
    if left <= 0.0 {
        return d;
    }
    d + TOP_SPEED * left
}

/// Highest score we accept for a run that has lasted `ms` on the server's clock.
pub fn allowed_score(ms: i64) -> i64 {
    (max_distance(ms) * TOTAL_SLACK + FLAT_SLACK_M) as i64
}

/// Shortest time (ms) in which a score can honestly be reached, for the admin review page.
pub fn fastest_possible_ms(score: i64) -> i64 {
    let target = (score as f64 - FLAT_SLACK_M).max(0.0) / TOTAL_SLACK;
    let (mut lo, mut hi) = (0i64, 48 * 3_600_000i64);
    while hi - lo > 1_000 {
        let mid = (lo + hi) / 2;
        if max_distance(mid) >= target { hi = mid } else { lo = mid }
    }
    hi
}

/// Furthest the runner can move between two checkpoints `ms` apart (dashing all the way).
fn allowed_step(ms: i64) -> f64 {
    DASH_SPEED * STEP_SLACK * (ms.max(0) as f64 / 1000.0) + STEP_FLAT_M
}

/// One line of a run's checkpoint log, as an admin sees it.
#[derive(Clone, Debug, Serialize)]
pub struct LogEntry {
    pub seq: i64,
    /// Milliseconds since the run token was issued (server clock).
    pub at_ms: i64,
    pub distance: f64,
    pub coins: i64,
    pub state: String,
    /// Set when this checkpoint broke a rule (or was ignored).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Latest progress of a run in play. Lives in memory only.
#[derive(Clone, Debug)]
pub struct RunProgress {
    pub user_name: String,
    pub token_hash: String,
    pub game_id: String,
    pub issued_at: DateTime<Utc>,
    /// Set for tournament runs (blue teddy bears only appear in those).
    pub tournament_id: Option<String>,
    pub last_seq: i64,
    pub last_distance: f64,
    pub last_at: DateTime<Utc>,
    pub count: i32,
    /// First rule the run broke, if any.
    pub flag: Option<String>,
    pub log: Vec<LogEntry>,
}

pub type RunProgressMap = Arc<DashMap<String, RunProgress>>;

#[derive(Debug, PartialEq)]
pub enum CheckpointOutcome {
    Recorded,
    /// Came too soon after the previous one; ignored.
    Ignored,
}

impl RunProgress {
    pub fn new(user_name: &str, token_hash: &str, game_id: &str, issued_at: DateTime<Utc>) -> Self {
        RunProgress {
            user_name: user_name.to_string(),
            token_hash: token_hash.to_string(),
            game_id: game_id.to_string(),
            issued_at,
            tournament_id: None,
            last_seq: 0,
            last_distance: 0.0,
            last_at: issued_at,
            count: 0,
            flag: None,
            log: Vec::new(),
        }
    }

    fn flag(&mut self, reason: &str) {
        if self.flag.is_none() {
            self.flag = Some(reason.to_string());
        }
    }

    fn log(&mut self, seq: i64, distance: f64, coins: i64, state: &str, now: DateTime<Utc>, note: Option<&str>) {
        if self.log.len() < MAX_LOG {
            self.log.push(LogEntry {
                seq,
                at_ms: (now - self.issued_at).num_milliseconds(),
                distance: if distance.is_finite() { distance } else { -1.0 },
                coins,
                state: state.chars().take(12).collect(),
                note: note.map(|n| n.to_string()),
            });
        }
    }

    pub fn apply(&mut self, seq: i64, distance: f64, coins: i64, state: &str, now: DateTime<Utc>) -> CheckpointOutcome {
        let gap_ms = (now - self.last_at).num_milliseconds();
        if self.count > 0 && gap_ms < MIN_CHECKPOINT_GAP_MS {
            self.log(seq, distance, coins, state, now, Some("Ignored: too soon after the last checkpoint"));
            return CheckpointOutcome::Ignored;
        }
        let mut note: Option<&str> = None;
        if seq <= self.last_seq {
            note = Some("Checkpoint repeated or out of order");
        } else if !distance.is_finite() || distance < 0.0 {
            note = Some("Invalid checkpoint distance");
        } else if self.game_id == GOLDEN_RUSH_GAME_ID {
            if distance + 1.0 < self.last_distance {
                note = Some("Distance went backwards");
            } else if distance - self.last_distance > allowed_step(gap_ms) {
                note = Some("Moved further between checkpoints than the game allows");
            } else if distance > allowed_score((now - self.issued_at).num_milliseconds()) as f64 {
                note = Some("Further than the time played allows");
            }
        }
        self.log(seq, distance, coins, state, now, note);
        if let Some(n) = note {
            self.flag(n);
        }
        if seq > self.last_seq {
            self.last_seq = seq;
        }
        if distance.is_finite() {
            self.last_distance = self.last_distance.max(distance);
        }
        self.last_at = now;
        self.count += 1;
        CheckpointOutcome::Recorded
    }
}

/// Checks that only need a run's times, so they also work for runs from game builds that don't
/// send checkpoints (and for runs submitted before these checks existed).
/// - `server_ms`: time from run token to submit on the server's clock.
/// - `game_ms`: run time reported by the game (None if the game never said the run started).
pub fn timing_issues(score: i64, server_ms: i64, game_ms: Option<i64>) -> Vec<String> {
    let mut v = Vec::new();
    if score > allowed_score(server_ms) {
        v.push("Score is higher than the time played allows".to_string());
    }
    match game_ms {
        None => {
            // A real game always reports a run start; tiny scores aren't worth flagging.
            if score > 1_000 {
                v.push("Score sent without the game reporting a run start".to_string());
            }
        }
        Some(g) => {
            // Both clocks measure real time from the run's start, so they should agree to
            // within network delays.
            if g > server_ms + 5_000 + server_ms / 50 {
                v.push("Game clock ran faster than real time (speed hack?)".to_string());
            } else if server_ms > g + 180_000 + server_ms / 10 {
                v.push("Run lasted much longer on the server than the game reports".to_string());
            }
        }
    }
    v
}

/// The server's notes on a submitted run. Nothing here rejects a score.
#[derive(Debug, Default)]
pub struct Review {
    /// Why the run looks suspicious (kept in game_runs.review_flag), if it does.
    pub flag: Option<String>,
    pub checkpoints: i32,
}

pub fn review_submit(
    game_id: &str,
    score: i64,
    game_ms: Option<i64>,
    issued_at: DateTime<Utc>,
    now: DateTime<Utc>,
    progress: Option<&RunProgress>,
) -> Review {
    let mut r = Review {
        checkpoints: progress.map(|p| p.count).unwrap_or(0),
        ..Default::default()
    };
    if game_id != GOLDEN_RUSH_GAME_ID {
        return r;
    }
    let server_ms = (now - issued_at).num_milliseconds().max(0);
    let mut reasons = timing_issues(score, server_ms, game_ms);
    match progress {
        Some(p) => {
            if let Some(f) = &p.flag {
                reasons.push(f.clone());
            }
            let since_last = (now - p.last_at).num_milliseconds();
            if score as f64 > p.last_distance + allowed_step(since_last) + 20.0 {
                reasons.push("Final score doesn't match the run's progress".to_string());
            }
            let expected = server_ms / CHECKPOINT_EVERY_MS;
            if server_ms > EXPECT_CHECKPOINTS_AFTER_MS && (p.count as i64) < expected / 3 {
                reasons.push(format!("Only {} of ~{} checkpoints", p.count, expected));
            }
        }
        None => {
            if server_ms > EXPECT_CHECKPOINTS_AFTER_MS {
                reasons.push("No checkpoints".to_string());
            }
        }
    }
    if !reasons.is_empty() {
        r.flag = Some(reasons.join("; "));
    }
    r
}

/// Drops progress for runs that went quiet long ago (abandoned tabs), so memory stays small.
pub fn prune(runs: &RunProgressMap, now: DateTime<Utc>) {
    if runs.len() > 500 {
        runs.retain(|_, p| now - p.last_at < Duration::hours(3));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t0() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-09T20:00:00Z").unwrap().with_timezone(&Utc)
    }

    fn cp(p: &mut RunProgress, seq: i64, d: f64, at: DateTime<Utc>) -> CheckpointOutcome {
        p.apply(seq, d, 0, "running", at)
    }

    #[test]
    fn curve_matches_the_game() {
        assert!((max_distance(15_000) - 135.0).abs() < 0.01);
        let six_min = max_distance(357_000);
        assert!(six_min > 7_950.0 && six_min < 8_050.0, "{}", six_min);
        // Overtime: the speed keeps rising to 36 m/s (reached ~16 min in), then holds.
        let forty_min = max_distance(40 * 60_000);
        assert!(forty_min > 78_000.0 && forty_min < 80_000.0, "{}", forty_min);
        // fastest_possible_ms is the inverse, with the same slack as the score check
        let ms = fastest_possible_ms(69_000);
        assert!(allowed_score(ms) >= 69_000 && allowed_score(ms - 2_000) < 69_000);
        assert!(ms > 30 * 60_000, "{}", ms);
    }

    #[test]
    fn honest_run_is_not_flagged() {
        let start = t0();
        let mut p = RunProgress::new("ann", "h", GOLDEN_RUSH_GAME_ID, start);
        let mut seq = 0;
        for s in (15..=600).step_by(15) {
            seq += 1;
            let d = max_distance(s * 1000) * 0.95;
            assert_eq!(cp(&mut p, seq, d, start + Duration::seconds(s)), CheckpointOutcome::Recorded);
        }
        assert!(p.flag.is_none(), "{:?}", p.flag);
        assert_eq!(p.log.len(), 40);
        let score = (max_distance(605_000) * 0.95) as i64;
        let r = review_submit(GOLDEN_RUSH_GAME_ID, score, Some(604_000), start, start + Duration::seconds(605), Some(&p));
        assert!(r.flag.is_none(), "{:?}", r.flag);
        assert_eq!(r.checkpoints, 40);
    }

    #[test]
    fn fake_scores_are_flagged_not_rejected() {
        let start = t0();
        let r = review_submit(GOLDEN_RUSH_GAME_ID, 69_000, None, start, start + Duration::minutes(2), None);
        assert!(r.flag.unwrap().contains("time played"));
        let r = review_submit(GOLDEN_RUSH_GAME_ID, 5_000, None, start, start + Duration::seconds(1), None);
        assert!(r.flag.is_some());
        let mut p = RunProgress::new("bob", "h", GOLDEN_RUSH_GAME_ID, start);
        cp(&mut p, 1, 100.0, start + Duration::seconds(15));
        cp(&mut p, 2, 5_000.0, start + Duration::seconds(30));
        assert!(p.flag.is_some());
        assert!(p.log[1].note.is_some(), "the bad checkpoint is marked in the log");
        let r = review_submit(GOLDEN_RUSH_GAME_ID, 5_000, None, start, start + Duration::seconds(400), Some(&p));
        assert!(r.flag.is_some());
    }

    #[test]
    fn final_score_must_follow_last_checkpoint() {
        let start = t0();
        let mut p = RunProgress::new("cy", "h", GOLDEN_RUSH_GAME_ID, start);
        cp(&mut p, 1, 300.0, start + Duration::seconds(30));
        let r = review_submit(GOLDEN_RUSH_GAME_ID, 3_000, None, start, start + Duration::seconds(45), Some(&p));
        assert!(r.flag.unwrap().contains("progress"));
        let r = review_submit(GOLDEN_RUSH_GAME_ID, 3_000, None, start, start + Duration::seconds(300), Some(&p));
        assert!(r.flag.unwrap().contains("checkpoints"));
    }

    #[test]
    fn spam_and_replays() {
        let start = t0();
        let mut p = RunProgress::new("dee", "h", GOLDEN_RUSH_GAME_ID, start);
        assert_eq!(cp(&mut p, 1, 100.0, start + Duration::seconds(15)), CheckpointOutcome::Recorded);
        assert_eq!(cp(&mut p, 2, 110.0, start + Duration::seconds(16)), CheckpointOutcome::Ignored);
        cp(&mut p, 1, 200.0, start + Duration::seconds(30));
        assert!(p.flag.is_some());
    }

    #[test]
    fn missing_checkpoints_are_flagged() {
        let start = t0();
        let r = review_submit(GOLDEN_RUSH_GAME_ID, 1_000, Some(179_000), start, start + Duration::minutes(3), None);
        assert_eq!(r.flag.as_deref(), Some("No checkpoints"));
    }

    #[test]
    fn timing_checks_for_old_builds() {
        // honest: game and server clocks agree
        assert!(timing_issues(8_000, 7 * 60_000, Some(7 * 60_000 - 3_000)).is_empty());
        // 133,000 needs well over an hour
        assert!(!timing_issues(133_000, 40 * 60_000, Some(40 * 60_000)).is_empty());
        assert!(timing_issues(133_000, 95 * 60_000, Some(95 * 60_000 - 5_000)).is_empty());
        // speed hack: game says 90 min, only 40 min really passed
        let v = timing_issues(30_000, 40 * 60_000, Some(90 * 60_000));
        assert!(v.iter().any(|r| r.contains("speed hack")), "{:?}", v);
        // fake run time: game says 2 min, server saw 90 min
        let v = timing_issues(20_000, 90 * 60_000, Some(2 * 60_000));
        assert!(v.iter().any(|r| r.contains("longer on the server")), "{:?}", v);
        // no run start reported
        let v = timing_issues(20_000, 30 * 60_000, None);
        assert!(v.iter().any(|r| r.contains("run start")), "{:?}", v);
        assert!(timing_issues(400, 60_000, None).is_empty());
    }

    #[test]
    fn other_games_are_not_checked() {
        let start = t0();
        let r = review_submit("game-other", 999_999, None, start, start + Duration::seconds(1), None);
        assert!(r.flag.is_none());
    }
}
