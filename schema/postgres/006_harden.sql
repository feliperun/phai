-- Migration 006: harden schema for financial precision and performance.
-- Mirrors schema/sqlite/006_harden.sql. Where SQLite converts REAL to TEXT
-- decimal strings, Postgres converts DOUBLE PRECISION to exact NUMERIC.
-- Must drop all views before altering tables they reference.

DROP VIEW IF EXISTS v_daily_pulse;
DROP VIEW IF EXISTS v_monthly_spend;
DROP VIEW IF EXISTS v_cashflow;
DROP VIEW IF EXISTS v_forecast_vs_actual;
DROP VIEW IF EXISTS v_card_summary;
DROP VIEW IF EXISTS v_uncategorized;

-- 1. Harden transactions.amount from floating point to exact NUMERIC.
DO $$
BEGIN
  IF EXISTS (
    SELECT 1
    FROM information_schema.columns
    WHERE table_schema = current_schema()
      AND table_name = 'transactions'
      AND column_name = 'amount'
      AND data_type <> 'numeric'
  ) THEN
    ALTER TABLE transactions
      ALTER COLUMN amount TYPE NUMERIC(18, 2)
      USING ROUND(amount::numeric, 2);
  END IF;
END
$$;

-- 2. Harden forecast.amount from floating point to exact NUMERIC.
DO $$
BEGIN
  IF EXISTS (
    SELECT 1
    FROM information_schema.columns
    WHERE table_schema = current_schema()
      AND table_name = 'forecast'
      AND column_name = 'amount'
      AND data_type <> 'numeric'
  ) THEN
    ALTER TABLE forecast
      ALTER COLUMN amount TYPE NUMERIC(18, 2)
      USING ROUND(amount::numeric, 2);
  END IF;
END
$$;

-- 3. Add indices for common query patterns.
CREATE INDEX IF NOT EXISTS idx_transactions_date ON transactions(transaction_date);
CREATE INDEX IF NOT EXISTS idx_transactions_account ON transactions(account_id);
CREATE INDEX IF NOT EXISTS idx_transactions_category ON transactions(category_id);
CREATE INDEX IF NOT EXISTS idx_forecast_due_date ON forecast(due_date);

-- 4. Recreate all views.

CREATE OR REPLACE VIEW v_daily_pulse AS
SELECT
  transaction_id,
  transaction_date,
  description,
  amount,
  category_id,
  source,
  payment_status,
  account_id
FROM transactions
ORDER BY transaction_date DESC, updated_at DESC;

CREATE OR REPLACE VIEW v_monthly_spend AS
SELECT
  to_char(transaction_date, 'YYYY-MM') AS month_ref,
  COALESCE(category_id, 'sem-categoria') AS category_id,
  COALESCE(account_id, 'sem-conta') AS account_id,
  ROUND(SUM(ABS(amount::numeric)), 2) AS expenses,
  COUNT(*) AS expense_count
FROM transactions
WHERE amount < 0
GROUP BY 1, 2, 3;

CREATE OR REPLACE VIEW v_cashflow AS
SELECT
  to_char(transaction_date, 'YYYY-MM') AS month_ref,
  ROUND(SUM(CASE WHEN amount > 0 THEN amount::numeric ELSE 0 END), 2) AS income,
  ROUND(SUM(CASE WHEN amount < 0 THEN ABS(amount::numeric) ELSE 0 END), 2) AS expenses,
  ROUND(SUM(amount::numeric), 2) AS net
FROM transactions
GROUP BY 1;

CREATE OR REPLACE VIEW v_forecast_vs_actual AS
WITH monthly_actuals AS (
  SELECT
    to_char(transaction_date, 'YYYY-MM') AS month_ref,
    COALESCE(account_id, '') AS account_id,
    COALESCE(category_id, '') AS category_id,
    ROUND(SUM(ABS(amount::numeric)), 2) AS actual_total
  FROM transactions
  WHERE amount < 0
  GROUP BY 1, 2, 3
)
SELECT
  f.forecast_id,
  COALESCE(to_char(f.due_date, 'YYYY-MM'), to_char(f.created_at, 'YYYY-MM')) AS month_ref,
  f.due_date,
  f.description,
  f.account_id,
  f.category_id,
  f.amount AS forecast_amount,
  COALESCE(ma.actual_total, 0) AS actual_amount,
  ROUND(f.amount::numeric - COALESCE(ma.actual_total, 0), 2) AS variance,
  f.status
FROM forecast f
LEFT JOIN monthly_actuals ma
  ON ma.month_ref = COALESCE(to_char(f.due_date, 'YYYY-MM'), to_char(f.created_at, 'YYYY-MM'))
  AND ma.account_id = COALESCE(f.account_id, '')
  AND ma.category_id = COALESCE(f.category_id, '');

CREATE OR REPLACE VIEW v_card_summary AS
SELECT
  to_char(t.transaction_date, 'YYYY-MM') AS month_ref,
  t.account_id,
  ROUND(SUM(CASE WHEN t.amount < 0 THEN ABS(t.amount::numeric) ELSE 0 END), 2) AS total_charges,
  ROUND(SUM(CASE WHEN t.payment_status IN ('pending', 'em_aberto', 'parcial') THEN ABS(t.amount::numeric) ELSE 0 END), 2) AS open_amount,
  COUNT(CASE WHEN t.amount < 0 THEN 1 END) AS transaction_count
FROM transactions t
JOIN accounts a ON a.account_id = t.account_id
WHERE a.account_type = 'credit'
GROUP BY 1, 2;

CREATE OR REPLACE VIEW v_uncategorized AS
SELECT
  transaction_id,
  transaction_date,
  description,
  amount,
  account_id,
  category_source,
  payment_status,
  source
FROM transactions
WHERE category_id IS NULL
   OR category_source IN ('unclassified', 'fallback');
