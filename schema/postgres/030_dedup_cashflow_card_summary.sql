-- Migration 030: dedup parity placeholder for Postgres (no-op).
-- Mirrors schema/sqlite/030_dedup_cashflow_card_summary.sql.
--
-- Companion to the 030 dedup migration in the other backend trees so the
-- numeric prefix stays aligned (AGENTS.md §3 Migrations). The actual dedup
-- rewrite for Postgres landed in migration 029; this file exists purely so
-- the Postgres ledger does not skip 030.

SELECT 1;
