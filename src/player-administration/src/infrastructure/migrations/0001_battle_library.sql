CREATE TABLE player_administration.saved_battles (
    id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    admin_id BIGINT NOT NULL CHECK (admin_id > 0),
    name TEXT NOT NULL CHECK (octet_length(name) BETWEEN 1 AND 128),
    name_key TEXT NOT NULL,
    map_name TEXT NOT NULL,
    setup JSONB NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    UNIQUE (admin_id, name_key)
);

CREATE INDEX saved_battles_by_admin
    ON player_administration.saved_battles (admin_id, id DESC);

CREATE TABLE player_administration.battle_history (
    id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    admin_id BIGINT NOT NULL CHECK (admin_id > 0),
    battle_id BIGINT NOT NULL CHECK (battle_id > 0),
    launch_key BYTEA NOT NULL UNIQUE CHECK (octet_length(launch_key) = 16),
    map_name TEXT NOT NULL,
    setup JSONB NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp()
);

CREATE INDEX battle_history_by_admin
    ON player_administration.battle_history (admin_id, id DESC);
