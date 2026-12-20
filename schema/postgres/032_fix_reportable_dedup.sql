-- Migration 032: fix v_transactions_reportable dedup (Postgres no-op).
-- Mirrors schema/sqlite/032_fix_reportable_dedup.sql.
--
-- The correlated-subquery issue only affects BigQuery. The Postgres reportable
-- view already computes its dedup filter with a local CTE in migration 028.
-- This file exists for cross-backend numbering parity.

SELECT 1;
