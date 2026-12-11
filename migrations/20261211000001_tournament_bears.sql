-- Blue teddy bear: a rare, luck-based prize that can appear during a tournament run.
-- The server decides who sees a bear (the game only shows it), caps how many can be won,
-- and keeps every offer so admins can see winners and mark them paid.
-- Idempotent: safe to run on every boot.
ALTER TABLE tournaments ADD COLUMN IF NOT EXISTS bear_total INT NOT NULL DEFAULT 0;     -- 0 = no bears
ALTER TABLE tournaments ADD COLUMN IF NOT EXISTS bear_prize INT NOT NULL DEFAULT 2000;  -- naira per bear

CREATE TABLE IF NOT EXISTS tournament_bears(
    id VARCHAR(50) PRIMARY KEY,
    tournament_id VARCHAR(50) NOT NULL REFERENCES tournaments(id) ON DELETE CASCADE,
    user_name VARCHAR(50) NOT NULL REFERENCES profiles(user_name) ON DELETE CASCADE,
    run_id VARCHAR(50) NOT NULL REFERENCES game_runs(id) ON DELETE CASCADE,
    status VARCHAR(10) NOT NULL DEFAULT 'OFFERED',  -- OFFERED until caught; an expired offer was missed
    prize INT NOT NULL,
    offered_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    expires_at TIMESTAMPTZ NOT NULL,
    won_at TIMESTAMPTZ,
    paid_at TIMESTAMPTZ,
    paid_by VARCHAR(50),
    CONSTRAINT tournament_bears_status CHECK (status IN ('OFFERED','WON'))
);
CREATE INDEX IF NOT EXISTS idx_tbears_tournament ON tournament_bears(tournament_id, status);
-- A player can win more than one bear. (An early draft limited it to one; drop that if present.)
DROP INDEX IF EXISTS ux_tbears_one_win;
