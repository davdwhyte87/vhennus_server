-- Bear Hour: blue teddy bears only come out during a daily window (7 pm Lagos time by default).
-- bear_hour_start is minutes after midnight in Lagos time (UTC+1, no daylight saving); 1140 = 7:00 pm.
-- Idempotent: safe to run on every boot.
ALTER TABLE tournaments ADD COLUMN IF NOT EXISTS bear_hour_start INT NOT NULL DEFAULT 1140;
ALTER TABLE tournaments ADD COLUMN IF NOT EXISTS bear_hour_minutes INT NOT NULL DEFAULT 60;

-- Bear Hour push notifications already sent (so a restart never sends one twice).
CREATE TABLE IF NOT EXISTS tournament_bear_notices(
    tournament_id VARCHAR(50) NOT NULL REFERENCES tournaments(id) ON DELETE CASCADE,
    hour_starts_at TIMESTAMPTZ NOT NULL,
    kind VARCHAR(10) NOT NULL,          -- 'soon' (10 minutes before) or 'live' (at the start)
    sent_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (tournament_id, hour_starts_at, kind)
);

-- Counting a Bear Hour's bears looks them up by when they were offered.
CREATE INDEX IF NOT EXISTS idx_tbears_offered ON tournament_bears(tournament_id, offered_at);
