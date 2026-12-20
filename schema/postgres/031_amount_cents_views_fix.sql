-- Migration 031: amount_cents views fix (Postgres no-op).
-- Mirrors schema/sqlite/031_amount_cents_views_fix.sql.
--
-- The views were already rewritten to use exact integer cents in migration
-- 028_amount_cents_views.sql. This file exists for cross-backend migration
-- numbering parity only.

SELECT 1;
