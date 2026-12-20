ALTER TABLE accounts.accounts
    ALTER COLUMN credits SET DEFAULT 200000,
    ALTER COLUMN gold SET DEFAULT 500,
    ALTER COLUMN progression SET DEFAULT '{
        "unlocks": [], "vehicle_xp": {}, "depot": {}, "installed": {},
        "cosmetics": {"owned": {}, "outfits": {}}, "premium_expires_at": 0,
        "equipment": {}, "directives": {}, "consumables": {}
    }'::jsonb,
    ALTER COLUMN crew_roster SET DEFAULT '{
        "members": {}, "previous_crews": {}, "auto_return": {},
        "accelerated_training": [], "next_id": 0
    }'::jsonb,
    ALTER COLUMN crew_roster SET NOT NULL;

ALTER TABLE accounts.owned_vehicles
    ALTER COLUMN ammunition SET NOT NULL,
    DROP COLUMN has_crew;
