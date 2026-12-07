-- Vhennus Games: catalog, free tournaments and score runs.
-- Idempotent: safe to run on every boot.
CREATE TABLE IF NOT EXISTS games(
    id VARCHAR(50) PRIMARY KEY,
    slug VARCHAR(60) UNIQUE NOT NULL,
    title VARCHAR(80) NOT NULL,
    genre VARCHAR(40) NOT NULL DEFAULT '',
    description VARCHAR(1000) NOT NULL DEFAULT '',
    cover_url TEXT NOT NULL DEFAULT '',
    banner_url TEXT NOT NULL DEFAULT '',
    build_url TEXT NOT NULL,
    is_active BOOLEAN NOT NULL DEFAULT TRUE,
    position INT NOT NULL DEFAULT 0,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS game_media(
    id VARCHAR(50) PRIMARY KEY,
    game_id VARCHAR(50) NOT NULL REFERENCES games(id) ON DELETE CASCADE,
    url TEXT NOT NULL,
    position INT NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_game_media_game ON game_media(game_id, position);

CREATE TABLE IF NOT EXISTS tournaments(
    id VARCHAR(50) PRIMARY KEY,
    game_id VARCHAR(50) NOT NULL REFERENCES games(id) ON DELETE CASCADE,
    title VARCHAR(100) NOT NULL,
    description VARCHAR(2000) NOT NULL DEFAULT '',
    banner_url TEXT NOT NULL DEFAULT '',
    starts_at TIMESTAMPTZ NOT NULL,
    ends_at TIMESTAMPTZ NOT NULL,
    max_attempts INT NOT NULL DEFAULT 0,   -- 0 = unlimited
    max_players INT NOT NULL DEFAULT 0,    -- 0 = unlimited
    is_cancelled BOOLEAN NOT NULL DEFAULT FALSE,
    created_by VARCHAR(50) NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT tournaments_time_order CHECK (ends_at > starts_at)
);
CREATE INDEX IF NOT EXISTS idx_tournaments_game_time ON tournaments(game_id, starts_at DESC);

CREATE TABLE IF NOT EXISTS tournament_entries(
    tournament_id VARCHAR(50) NOT NULL REFERENCES tournaments(id) ON DELETE CASCADE,
    user_name VARCHAR(50) NOT NULL REFERENCES profiles(user_name) ON DELETE CASCADE,
    best_score BIGINT NOT NULL DEFAULT 0,
    best_at TIMESTAMPTZ,                   -- tie-break: earlier best ranks higher
    attempts_used INT NOT NULL DEFAULT 0,
    joined_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (tournament_id, user_name)
);
CREATE INDEX IF NOT EXISTS idx_tentries_board ON tournament_entries(tournament_id, best_score DESC, best_at ASC);
CREATE INDEX IF NOT EXISTS idx_tentries_user ON tournament_entries(user_name);

CREATE TABLE IF NOT EXISTS game_runs(
    id VARCHAR(50) PRIMARY KEY,
    game_id VARCHAR(50) NOT NULL REFERENCES games(id) ON DELETE CASCADE,
    user_name VARCHAR(50) NOT NULL REFERENCES profiles(user_name) ON DELETE CASCADE,
    tournament_id VARCHAR(50) REFERENCES tournaments(id) ON DELETE CASCADE,
    token_hash VARCHAR(64) UNIQUE NOT NULL, -- sha256 of the run token; the token is never stored
    status VARCHAR(12) NOT NULL DEFAULT 'ISSUED',
    score BIGINT,
    duration_ms INT,
    issued_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    submitted_at TIMESTAMPTZ,
    expires_at TIMESTAMPTZ NOT NULL,
    CONSTRAINT game_runs_status CHECK (status IN ('ISSUED','SUBMITTED','REJECTED'))
);
CREATE INDEX IF NOT EXISTS idx_game_runs_user ON game_runs(user_name, issued_at DESC);
CREATE INDEX IF NOT EXISTS idx_game_runs_tournament ON game_runs(tournament_id) WHERE tournament_id IS NOT NULL;

-- First game
INSERT INTO games(id, slug, title, genre, description, cover_url, banner_url, build_url, position)
VALUES ('game-golden-rush', 'golden-rush', 'Golden Rush', 'Arcade',
        'Race through the canyon, dodge the rocks and grab every gold coin. The further you run, the higher your score.',
        '/games/golden-rush/cover.jpg', '/games/golden-rush/banner.jpg', '/games/golden-rush/index.html', 0)
ON CONFLICT (slug) DO NOTHING;

INSERT INTO game_media(id, game_id, url, position) VALUES
  ('gm-golden-rush-0', 'game-golden-rush', '/games/golden-rush/shot-0.jpg', 0),
  ('gm-golden-rush-1', 'game-golden-rush', '/games/golden-rush/shot-1.jpg', 1),
  ('gm-golden-rush-2', 'game-golden-rush', '/games/golden-rush/shot-2.jpg', 2),
  ('gm-golden-rush-3', 'game-golden-rush', '/games/golden-rush/shot-3.jpg', 3)
ON CONFLICT (id) DO NOTHING;
