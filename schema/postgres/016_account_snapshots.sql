-- Migration 016: account balance snapshots.
-- Mirrors schema/sqlite/016_account_snapshots.sql using native Postgres
-- NUMERIC amounts, DATE snapshot dates, and TIMESTAMPTZ timestamps.

CREATE TABLE IF NOT EXISTS account_snapshots (
  snapshot_id       TEXT PRIMARY KEY,
  account_id        TEXT NOT NULL REFERENCES accounts(account_id),
  snapshot_date     DATE NOT NULL,
  balance           NUMERIC(18, 2),
  credit_limit      NUMERIC(18, 2),
  currency_code     TEXT,
  source            TEXT NOT NULL,
  actor_id          TEXT NOT NULL,
  idempotency_key   TEXT NOT NULL UNIQUE,
  metadata_json     JSONB NOT NULL DEFAULT '{}'::jsonb,
  created_at        TIMESTAMPTZ NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_account_snapshots_account_date
  ON account_snapshots(account_id, snapshot_date DESC);
