-- Migration 044: transaction splits and split review policies.
-- Mirrors the BigQuery split tables from schema/bigquery/014_transaction_splits.sql
-- with native Postgres types: NUMERIC for monetary amounts, JSONB for metadata,
-- and TIMESTAMPTZ for audit timestamps.
--
-- The four-table split/receipt feature is BigQuery-only at this point in the
-- migration trees, so this Postgres migration has no SQLite/BigQuery mirror
-- after 043. It carries every column that survives the BigQuery tree.
--
-- Idempotent: guarded CREATE TABLE / CREATE INDEX.

CREATE TABLE IF NOT EXISTS transaction_splits (
  split_id              TEXT PRIMARY KEY,
  parent_transaction_id TEXT NOT NULL REFERENCES transactions(transaction_id),
  payload_hash          TEXT NOT NULL,
  status                TEXT NOT NULL,
  source                TEXT NOT NULL,
  notes                 TEXT,
  actor_id              TEXT NOT NULL,
  idempotency_key       TEXT NOT NULL,
  metadata_json         JSONB NOT NULL DEFAULT '{}'::jsonb,
  created_at            TIMESTAMPTZ NOT NULL,
  updated_at            TIMESTAMPTZ NOT NULL
);

CREATE TABLE IF NOT EXISTS transaction_split_lines (
  split_line_id         TEXT PRIMARY KEY,
  split_id              TEXT NOT NULL REFERENCES transaction_splits(split_id),
  parent_transaction_id TEXT NOT NULL REFERENCES transactions(transaction_id),
  line_index            BIGINT NOT NULL,
  description           TEXT NOT NULL,
  amount                NUMERIC(18, 2) NOT NULL,
  category_id           TEXT,
  category_source       TEXT NOT NULL,
  context               TEXT,
  status                TEXT NOT NULL,
  actor_id              TEXT NOT NULL,
  idempotency_key       TEXT NOT NULL,
  metadata_json         JSONB NOT NULL DEFAULT '{}'::jsonb,
  created_at            TIMESTAMPTZ NOT NULL,
  updated_at            TIMESTAMPTZ NOT NULL
);

CREATE TABLE IF NOT EXISTS split_review_policies (
  policy_id             TEXT PRIMARY KEY,
  name                  TEXT NOT NULL,
  match_type            TEXT NOT NULL,
  match_value           TEXT NOT NULL,
  min_abs_amount        NUMERIC(18, 2),
  status                TEXT NOT NULL,
  actor_id              TEXT NOT NULL,
  idempotency_key       TEXT NOT NULL,
  metadata_json         JSONB NOT NULL DEFAULT '{}'::jsonb,
  created_at            TIMESTAMPTZ NOT NULL,
  updated_at            TIMESTAMPTZ NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_transaction_splits_parent
  ON transaction_splits(parent_transaction_id);

CREATE INDEX IF NOT EXISTS idx_transaction_split_lines_split
  ON transaction_split_lines(split_id);

CREATE INDEX IF NOT EXISTS idx_transaction_split_lines_parent
  ON transaction_split_lines(parent_transaction_id);
