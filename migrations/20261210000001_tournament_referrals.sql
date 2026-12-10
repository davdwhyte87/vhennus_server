-- Tournament referrals: who invited each player (set once, when they join through an invite link).
-- Only another player in the same tournament can be a referrer. Counts are shown to admins only.
ALTER TABLE tournament_entries ADD COLUMN IF NOT EXISTS referred_by VARCHAR(50) REFERENCES profiles(user_name) ON DELETE SET NULL;
ALTER TABLE tournament_entries ADD COLUMN IF NOT EXISTS referred_at TIMESTAMPTZ;
CREATE INDEX IF NOT EXISTS idx_tentries_referred_by ON tournament_entries(tournament_id, referred_by) WHERE referred_by IS NOT NULL;
