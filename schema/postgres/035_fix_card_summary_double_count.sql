-- Migration 035: fix v_card_summary double-counting (Postgres no-op).
-- Mirrors schema/sqlite/035_fix_card_summary_double_count.sql.
--
-- The double-counting issue only affects BigQuery (v_card_summary reads from
-- transactions directly). The Postgres card views already read from
-- v_transactions_reportable via migrations 029 and 033. This file exists for
-- cross-backend numbering parity.

SELECT 1;
