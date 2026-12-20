-- Mirrors schema/sqlite/004_create_reporting_views.sql. Date bucketing uses
-- to_char instead of strftime, and amounts are cast to NUMERIC for exact
-- rounding in Postgres.

CREATE OR REPLACE VIEW v_monthly_spend AS
SELECT
  to_char(transaction_date, 'YYYY-MM') AS month_ref,
  COALESCE(category_id, 'sem-categoria') AS category_id,
  COALESCE(account_id, 'sem-conta') AS account_id,
  ROUND(SUM(CASE WHEN amount < 0 THEN ABS(amount::numeric) ELSE 0 END), 2) AS expenses,
  SUM(CASE WHEN amount < 0 THEN 1 ELSE 0 END) AS expense_count
FROM transactions
GROUP BY 1, 2, 3;

DROP VIEW IF EXISTS v_cashflow;

CREATE OR REPLACE VIEW v_cashflow AS
SELECT
  to_char(transaction_date, 'YYYY-MM') AS month_ref,
  ROUND(SUM(CASE WHEN amount > 0 THEN amount::numeric ELSE 0 END), 2) AS income,
  ROUND(SUM(CASE WHEN amount < 0 THEN ABS(amount::numeric) ELSE 0 END), 2) AS expenses,
  ROUND(SUM(amount::numeric), 2) AS net
FROM transactions
GROUP BY 1;

CREATE OR REPLACE VIEW v_forecast_vs_actual AS
SELECT
  f.forecast_id,
  COALESCE(to_char(f.due_date, 'YYYY-MM'), to_char(f.created_at, 'YYYY-MM')) AS month_ref,
  f.due_date,
  f.description,
  f.account_id,
  f.category_id,
  f.amount AS forecast_amount,
  ROUND(COALESCE(SUM(CASE
    WHEN to_char(t.transaction_date, 'YYYY-MM') = COALESCE(to_char(f.due_date, 'YYYY-MM'), to_char(f.created_at, 'YYYY-MM'))
     AND COALESCE(t.account_id, '') = COALESCE(f.account_id, '')
     AND COALESCE(t.category_id, '') = COALESCE(f.category_id, '')
    THEN ABS(t.amount::numeric) ELSE 0 END), 0), 2) AS actual_amount,
  ROUND(f.amount::numeric - COALESCE(SUM(CASE
    WHEN to_char(t.transaction_date, 'YYYY-MM') = COALESCE(to_char(f.due_date, 'YYYY-MM'), to_char(f.created_at, 'YYYY-MM'))
     AND COALESCE(t.account_id, '') = COALESCE(f.account_id, '')
     AND COALESCE(t.category_id, '') = COALESCE(f.category_id, '')
    THEN ABS(t.amount::numeric) ELSE 0 END), 0), 2) AS variance,
  f.status
FROM forecast f
LEFT JOIN transactions t ON 1 = 1
GROUP BY 1, 2, 3, 4, 5, 6, 7, 10;

DROP VIEW IF EXISTS v_card_summary;

CREATE OR REPLACE VIEW v_card_summary AS
SELECT
  to_char(t.transaction_date, 'YYYY-MM') AS month_ref,
  t.account_id,
  ROUND(SUM(CASE WHEN t.amount < 0 THEN ABS(t.amount::numeric) ELSE 0 END), 2) AS total_charges,
  ROUND(SUM(CASE WHEN t.payment_status IN ('pending', 'em_aberto', 'parcial') THEN ABS(t.amount::numeric) ELSE 0 END), 2) AS open_amount,
  COUNT(*) AS transaction_count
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
