-- Mirrors schema/sqlite/002_add_forecast.sql. Amount is DOUBLE PRECISION
-- here and is hardened to exact NUMERIC in 006_harden.sql.

CREATE TABLE IF NOT EXISTS forecast (
  forecast_id TEXT PRIMARY KEY,
  due_date DATE NOT NULL,
  description TEXT NOT NULL,
  amount DOUBLE PRECISION NOT NULL,
  category_id TEXT,
  account_id TEXT,
  status TEXT NOT NULL,
  recurrence TEXT,
  actor_id TEXT NOT NULL,
  idempotency_key TEXT NOT NULL,
  metadata_json JSONB NOT NULL DEFAULT '{}'::jsonb,
  created_at TIMESTAMPTZ NOT NULL,
  updated_at TIMESTAMPTZ NOT NULL
);
