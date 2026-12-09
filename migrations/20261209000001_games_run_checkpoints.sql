-- Anti-cheat: how many progress checkpoints a run sent, why it was flagged (if it was), and
-- its checkpoint log for admin review. Flagged runs still count; admins decide.
ALTER TABLE game_runs ADD COLUMN IF NOT EXISTS checkpoints INT NOT NULL DEFAULT 0;
ALTER TABLE game_runs ADD COLUMN IF NOT EXISTS review_flag TEXT;
ALTER TABLE game_runs ADD COLUMN IF NOT EXISTS checkpoint_log JSONB;
CREATE INDEX IF NOT EXISTS idx_game_runs_flagged ON game_runs(tournament_id, issued_at DESC) WHERE review_flag IS NOT NULL;
