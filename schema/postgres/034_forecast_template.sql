-- Migration 034: forecast_template (ADR-0016).
-- Mirrors schema/sqlite/034_forecast_template.sql.
--
-- `forecast_template` carries the *rule* that generates forecast instances
-- (one row per recurring expectation: an installment chain, a detected
-- subscription, a fixed monthly bill, or a per-category envelope).
-- The existing `forecast` table stays as the *instance* table consumed by
-- the chart / reports; three new optional columns link each instance back to
-- its template and to the realized transaction (when reconciled).
--
-- Postgres uses NUMERIC for monetary bounds, DATE for the template window,
-- JSONB for metadata, and TIMESTAMPTZ for the realization timestamp.
-- Idempotent: guarded CREATE TABLE / ADD COLUMN / CREATE INDEX. No data is
-- migrated — pre-existing manual forecasts simply have NULL template_id and
-- continue to behave as one-shot entries.

CREATE TABLE IF NOT EXISTS forecast_template (
  template_id        TEXT PRIMARY KEY,
  kind               TEXT NOT NULL,            -- 'installment'|'subscription'|'fixed'|'envelope'
  description        TEXT NOT NULL,
  merchant_pattern   TEXT,
  category_id        TEXT,
  account_id         TEXT,
  amount             NUMERIC(18, 2) NOT NULL,  -- signed magnitude (positive=inflow)
  amount_lower       NUMERIC(18, 2),
  amount_upper       NUMERIC(18, 2),
  cadence            TEXT NOT NULL,            -- 'monthly'|'weekly'|'one-shot'|'card-cycle'
  next_due_day       INTEGER,
  start_date         DATE NOT NULL,
  end_date           DATE,
  remaining_count    INTEGER,
  source             TEXT NOT NULL,            -- 'detected'|'manual'
  confidence         DOUBLE PRECISION,
  status             TEXT NOT NULL,            -- 'ativo'|'pausado'|'descartado'
  metadata_json      JSONB NOT NULL DEFAULT '{}'::jsonb,
  actor_id           TEXT NOT NULL,
  idempotency_key    TEXT NOT NULL UNIQUE,
  created_at         TIMESTAMPTZ NOT NULL,
  updated_at         TIMESTAMPTZ NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_forecast_template_kind_status
  ON forecast_template(kind, status);

CREATE INDEX IF NOT EXISTS idx_forecast_template_account
  ON forecast_template(account_id);

-- Forecast instances gain a link to their generator template and to the
-- realised transaction that closed them. Both are nullable so existing
-- rows are unaffected.
ALTER TABLE forecast ADD COLUMN IF NOT EXISTS template_id TEXT;
ALTER TABLE forecast ADD COLUMN IF NOT EXISTS realized_transaction_id TEXT;
ALTER TABLE forecast ADD COLUMN IF NOT EXISTS realized_at TIMESTAMPTZ;

CREATE INDEX IF NOT EXISTS idx_forecast_template_id
  ON forecast(template_id);
CREATE INDEX IF NOT EXISTS idx_forecast_realized_transaction_id
  ON forecast(realized_transaction_id);
