-- Migration 018: enrichment foundation: idempotency column + CNPJ cache.
-- Mirrors schema/sqlite/018_enrichment.sql. The SQLite INTEGER 0/1 `found`
-- flag maps to native BOOLEAN, and JSON payloads map to JSONB.

ALTER TABLE transactions ADD COLUMN IF NOT EXISTS enrichment_attempted_at TIMESTAMPTZ;

CREATE TABLE IF NOT EXISTS cnpj_cache (
  cnpj TEXT PRIMARY KEY,
  found BOOLEAN NOT NULL,
  data_json JSONB,
  fetched_at TIMESTAMPTZ NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_cnpj_cache_fetched ON cnpj_cache(fetched_at);
