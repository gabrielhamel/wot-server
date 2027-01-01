CREATE TABLE accounts.battle_reports (
    receipt_id BIGINT GENERATED ALWAYS AS IDENTITY,
    account_id BIGINT NOT NULL REFERENCES accounts.accounts(id) ON DELETE CASCADE,
    arena_id BIGINT NOT NULL CHECK (arena_id > 0),
    details BYTEA CHECK (octet_length(details) BETWEEN 1 AND 1048576),
    notification BYTEA CHECK (octet_length(notification) BETWEEN 1 AND 65536),
    acknowledged BOOLEAN NOT NULL DEFAULT FALSE,
    PRIMARY KEY (account_id, arena_id),
    CHECK ((details IS NULL) = (notification IS NULL))
);

CREATE INDEX recent_battle_reports ON accounts.battle_reports(account_id, receipt_id DESC)
    WHERE details IS NOT NULL;
