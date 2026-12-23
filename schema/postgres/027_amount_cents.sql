-- Migration 027: add amount_cents INTEGER column to transactions.
--
-- ADR-0003 requires decimal-precise aggregation. Postgres already stores
-- `amount` as exact NUMERIC, but the companion integer-cent column exists
-- for exact integer SUM semantics. Postgres 17 only supports STORED
-- generated columns.
--
-- Idempotent: ADD COLUMN IF NOT EXISTS is a no-op on repeated migrate runs.

ALTER TABLE transactions ADD COLUMN IF NOT EXISTS amount_cents INTEGER
  GENERATED ALWAYS AS (CAST(ROUND(amount * 100) AS INTEGER)) STORED;
