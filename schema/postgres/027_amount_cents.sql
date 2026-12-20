-- Migration 027: add amount_cents INTEGER column to transactions.
-- Mirrors schema/sqlite/027_amount_cents.sql.
--
-- ADR-0003 requires decimal-precise aggregation. Postgres already stores
-- `amount` as exact NUMERIC, but the companion integer-cent column exists
-- for cross-backend query compatibility and exact integer SUM semantics.
--
-- SQLite uses a VIRTUAL generated column because macOS's bundled SQLite
-- rejects ALTER TABLE ADD COLUMN ... STORED. Postgres 17 only supports
-- STORED generated columns, so that is the documented dialect divergence;
-- the expression and derived values are identical.
--
-- Idempotent: ADD COLUMN IF NOT EXISTS is a no-op on repeated migrate runs.

ALTER TABLE transactions ADD COLUMN IF NOT EXISTS amount_cents INTEGER
  GENERATED ALWAYS AS (CAST(ROUND(amount * 100) AS INTEGER)) STORED;
