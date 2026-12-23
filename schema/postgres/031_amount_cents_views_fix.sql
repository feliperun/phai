-- Migration 031: reserved no-op.
--
-- The views were already rewritten to use exact integer cents in migration
-- 028_amount_cents_views.sql. This file exists only to keep the
-- numbering contiguous.

SELECT 1;
