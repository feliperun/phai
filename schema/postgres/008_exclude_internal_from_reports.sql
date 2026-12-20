-- Migration 008: exclude internal movements from aggregate reports.
-- Mirrors schema/sqlite/008_exclude_internal_from_reports.sql.
-- Credit-card bill payments are transfers between own accounts, not real
-- expenses. Category: credit-card-payment.

DROP VIEW IF EXISTS v_monthly_spend;
DROP VIEW IF EXISTS v_cashflow;
DROP VIEW IF EXISTS v_forecast_vs_actual;
DROP VIEW IF EXISTS v_card_summary;

CREATE VIEW v_monthly_spend AS
SELECT
  to_char(transaction_date, 'YYYY-MM') AS month_ref,
  COALESCE(category_id, 'sem-categoria') AS category_id,
  COALESCE(account_id, 'sem-conta') AS account_id,
  ROUND(SUM(ABS(amount::numeric)), 2) AS expenses,
  COUNT(*) AS expense_count
FROM transactions
WHERE amount < 0
  AND COALESCE(category_id, '') NOT IN ('credit-card-payment')
GROUP BY 1, 2, 3;

CREATE VIEW v_cashflow AS
SELECT
  to_char(transaction_date, 'YYYY-MM') AS month_ref,
  ROUND(SUM(CASE WHEN amount > 0 THEN amount::numeric ELSE 0 END), 2) AS income,
  ROUND(SUM(CASE WHEN amount < 0 THEN ABS(amount::numeric) ELSE 0 END), 2) AS expenses,
  ROUND(SUM(amount::numeric), 2) AS net
FROM transactions
WHERE COALESCE(category_id, '') NOT IN ('credit-card-payment')
GROUP BY 1;

CREATE VIEW v_forecast_vs_actual AS
WITH monthly_actuals AS (
  SELECT
    to_char(transaction_date, 'YYYY-MM') AS month_ref,
    COALESCE(account_id, '') AS account_id,
    COALESCE(category_id, '') AS category_id,
    ROUND(SUM(ABS(amount::numeric)), 2) AS actual_total
  FROM transactions
  WHERE amount < 0
    AND COALESCE(category_id, '') NOT IN ('credit-card-payment')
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

CREATE VIEW v_card_summary AS
SELECT
  to_char(t.transaction_date, 'YYYY-MM') AS month_ref,
  t.account_id,
  ROUND(SUM(CASE WHEN t.amount < 0 THEN ABS(t.amount::numeric) ELSE 0 END), 2) AS total_charges,
  ROUND(SUM(CASE WHEN t.payment_status IN ('pending', 'em_aberto', 'parcial') THEN ABS(t.amount::numeric) ELSE 0 END), 2) AS open_amount,
  COUNT(CASE WHEN t.amount < 0 THEN 1 END) AS transaction_count
FROM transactions t
JOIN accounts a ON a.account_id = t.account_id
WHERE a.account_type = 'credit'
  AND COALESCE(t.category_id, '') NOT IN ('credit-card-payment')
GROUP BY 1, 2;
