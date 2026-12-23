-- Migration 032: reserved no-op.
--
-- The reportable view already computes its dedup filter with a local CTE in
-- migration 028. This file keeps the numbering contiguous.

SELECT 1;
