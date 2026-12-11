CREATE TABLE accounts.grant_receipts (
    operation_id VARCHAR(64) PRIMARY KEY,
    account_id BIGINT NOT NULL REFERENCES accounts.accounts(id) ON DELETE CASCADE,
    grant_payload JSONB NOT NULL,
    committed_revision BIGINT NOT NULL CHECK (committed_revision > 0)
);
CREATE INDEX grant_receipts_account ON accounts.grant_receipts(account_id);
