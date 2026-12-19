-- Migration 045: receipt items.
-- Mirrors the BigQuery receipt_items table from schema/bigquery/014_transaction_splits.sql
-- with native Postgres types: NUMERIC for quantities and prices, JSONB for
-- metadata, and TIMESTAMPTZ for audit timestamps.
--
-- Receipt items reference their parent transaction and, when known, the split
-- and split line they belong to. Idempotent: guarded CREATE TABLE / CREATE INDEX.

CREATE TABLE IF NOT EXISTS receipt_items (
  receipt_item_id       TEXT PRIMARY KEY,
  parent_transaction_id TEXT NOT NULL REFERENCES transactions(transaction_id),
  split_id              TEXT REFERENCES transaction_splits(split_id),
  split_line_id         TEXT REFERENCES transaction_split_lines(split_line_id),
  item_index            BIGINT NOT NULL,
  description           TEXT NOT NULL,
  quantity              NUMERIC,
  unit                  TEXT,
  unit_price            NUMERIC(18, 2),
  total_price           NUMERIC(18, 2),
  code                  TEXT,
  store_name            TEXT,
  status                TEXT NOT NULL,
  actor_id              TEXT NOT NULL,
  idempotency_key       TEXT NOT NULL,
  metadata_json         JSONB NOT NULL DEFAULT '{}'::jsonb,
  created_at            TIMESTAMPTZ NOT NULL,
  updated_at            TIMESTAMPTZ NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_receipt_items_parent
  ON receipt_items(parent_transaction_id);

CREATE INDEX IF NOT EXISTS idx_receipt_items_split
  ON receipt_items(split_id);

CREATE INDEX IF NOT EXISTS idx_receipt_items_split_line
  ON receipt_items(split_line_id);
