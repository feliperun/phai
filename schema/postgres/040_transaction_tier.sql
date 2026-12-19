-- 040_transaction_tier.sql — per-transaction commitment-tier override.
-- Mirrors schema/sqlite/040_transaction_tier.sql. Postgres uses TIMESTAMPTZ
-- for the audit timestamp.
--
-- Per-transaction commitment-tier override (locked | cancellable | variable).
-- Sparse: only transactions the user manually pins land here; every other
-- transaction's tier is derived at read time (installment/subscription flags).
-- Generic infrastructure only — the rows are user data, the table carries no
-- personal counterparties or labels.
--
-- Idempotent.

CREATE TABLE IF NOT EXISTS transaction_tier (
  transaction_id   TEXT PRIMARY KEY,
  tier             TEXT NOT NULL,
  actor_id         TEXT NOT NULL,
  idempotency_key  TEXT NOT NULL,
  updated_at       TIMESTAMPTZ NOT NULL
);
