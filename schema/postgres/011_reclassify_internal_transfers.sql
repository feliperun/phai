-- Migration 011: reserved no-op.
-- Mirrors schema/sqlite/011_reclassify_internal_transfers.sql.
-- User-specific reclassification rules must not be embedded in shared
-- migrations. Store them in the private `rules` table instead.
SELECT 1;
