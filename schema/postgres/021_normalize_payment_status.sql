-- Migration 021: canonicalise payment_status vocabulary.
-- Mirrors schema/sqlite/021_normalize_payment_status.sql.
--
-- Canonical values:
--   posted      — final on a closed bill (or settled on a checking account)
--   pending     — on the current open cycle, awaiting closure
--   installment — future parcela of an installment chain
--
-- 1. UPDATE existing rows to the canonical vocabulary (idempotent on re-run).
-- 2. Rewrite v_card_summary so `open_amount` sums only `pending`, plus a new
--    `installments_future` column that surfaces parcela exposure.
-- 3. Rewrite v_card_open_now to follow the new shape (inlined so earlier
--    migrations that drop v_card_summary stay replayable).

UPDATE transactions SET payment_status = 'posted'      WHERE payment_status IN ('pago', 'confirmed');
UPDATE transactions SET payment_status = 'pending'     WHERE payment_status IN ('em_aberto', 'unconfirmed');
UPDATE transactions SET payment_status = 'installment' WHERE payment_status = 'parcial';

DROP VIEW IF EXISTS v_card_open_now;
DROP VIEW IF EXISTS v_card_summary;

CREATE VIEW v_card_summary AS
WITH cycles AS (
  SELECT
    t.transaction_id,
    t.transaction_date,
    t.amount,
    t.account_id,
    t.payment_status,
    t.category_id,
    a.account_type,
    CASE
      WHEN COALESCE(a.metadata_json ->> 'billing_closing_day', '') = ''
        THEN to_char(t.transaction_date, 'YYYY-MM')
      WHEN EXTRACT(DAY FROM t.transaction_date)::int
           <= (a.metadata_json ->> 'billing_closing_day')::int
        THEN to_char(t.transaction_date, 'YYYY-MM')
      ELSE to_char(
        date_trunc('month', t.transaction_date) + INTERVAL '1 month',
        'YYYY-MM'
      )
    END AS cycle_ref
  FROM transactions t
  JOIN accounts a ON a.account_id = t.account_id
)
SELECT
  cycle_ref AS month_ref,
  account_id,
  ROUND(SUM(CASE WHEN amount < 0 THEN ABS(amount::numeric) ELSE 0 END), 2) AS total_charges,
  ROUND(SUM(CASE WHEN payment_status = 'pending' THEN ABS(amount::numeric) ELSE 0 END), 2) AS open_amount,
  ROUND(SUM(CASE WHEN payment_status = 'installment' THEN ABS(amount::numeric) ELSE 0 END), 2) AS installments_future,
  COUNT(CASE WHEN amount < 0 THEN 1 END) AS transaction_count
FROM cycles
WHERE account_type = 'credit'
  AND COALESCE(category_id, '') NOT IN (SELECT category_id FROM internal_categories)
GROUP BY 1, 2;

CREATE VIEW v_card_open_now AS
WITH cycles AS (
  SELECT
    t.transaction_id,
    t.transaction_date,
    t.amount,
    t.account_id,
    t.payment_status,
    t.category_id,
    a.account_type,
    CASE
      WHEN COALESCE(a.metadata_json ->> 'billing_closing_day', '') = ''
        THEN to_char(t.transaction_date, 'YYYY-MM')
      WHEN EXTRACT(DAY FROM t.transaction_date)::int
           <= (a.metadata_json ->> 'billing_closing_day')::int
        THEN to_char(t.transaction_date, 'YYYY-MM')
      ELSE to_char(
        date_trunc('month', t.transaction_date) + INTERVAL '1 month',
        'YYYY-MM'
      )
    END AS cycle_ref
  FROM transactions t
  JOIN accounts a ON a.account_id = t.account_id
),
card_summary AS (
  SELECT
    cycle_ref AS month_ref,
    account_id,
    ROUND(SUM(CASE WHEN amount < 0 THEN ABS(amount::numeric) ELSE 0 END), 2) AS total_charges,
    ROUND(SUM(CASE WHEN payment_status = 'pending' THEN ABS(amount::numeric) ELSE 0 END), 2) AS open_amount,
    ROUND(SUM(CASE WHEN payment_status = 'installment' THEN ABS(amount::numeric) ELSE 0 END), 2) AS installments_future,
    COUNT(CASE WHEN amount < 0 THEN 1 END) AS transaction_count
  FROM cycles
  WHERE account_type = 'credit'
    AND COALESCE(category_id, '') NOT IN (SELECT category_id FROM internal_categories)
  GROUP BY 1, 2
),
latest_open AS (
  SELECT
    account_id,
    MAX(month_ref) AS month_ref
  FROM card_summary
  WHERE open_amount > 0
  GROUP BY account_id
)
SELECT
  cs.month_ref,
  cs.account_id,
  cs.total_charges,
  cs.open_amount,
  cs.installments_future,
  cs.transaction_count
FROM card_summary cs
JOIN latest_open lo
  ON lo.account_id = cs.account_id
  AND lo.month_ref = cs.month_ref;
