-- Migration 039: converge v_card_summary's cycle boundary with cash_month.
-- Mirrors schema/sqlite/039_card_summary_closing_boundary.sql. Postgres uses
-- JSONB extraction, to_char month bucketing, and native NUMERIC amounts.
--
-- v_card_summary used `day <= closing_day → current cycle`, but the canonical
-- cash_month (migration 037) uses `day < closing_day → current cycle` (a
-- charge ON the closing day is the first of the next cycle). The card panel
-- (v_card_open_now → v_card_summary) and the cashflow chart (cash_month)
-- therefore disagreed on a charge dated exactly on the closing day. This
-- aligns v_card_summary to the same `< closing_day` boundary so every card
-- surface shares one cycle rule. Only the boundary changes; totals and columns
-- are identical.
--
-- Postgres note: v_card_open_now is inlined from base tables (with the
-- reportable legacy + ofx dedup predicates) so earlier migrations that drop
-- and recreate v_card_summary remain replayable on repeated migrate runs.

DROP VIEW IF EXISTS v_card_open_now;
DROP VIEW IF EXISTS v_card_summary;

CREATE VIEW v_card_summary AS
WITH cycles AS (
  SELECT
    t.transaction_id,
    t.transaction_date,
    t.amount,
    t.amount_cents,
    t.account_id,
    t.payment_status,
    t.category_id,
    a.account_type,
    CASE
      WHEN COALESCE(a.metadata_json ->> 'billing_closing_day', '') = ''
        THEN to_char(t.transaction_date, 'YYYY-MM')
      WHEN EXTRACT(DAY FROM t.transaction_date)::int
           < (a.metadata_json ->> 'billing_closing_day')::int
        THEN to_char(t.transaction_date, 'YYYY-MM')
      ELSE to_char(
        date_trunc('month', t.transaction_date) + INTERVAL '1 month',
        'YYYY-MM'
      )
    END AS cycle_ref
  FROM v_transactions_reportable t
  JOIN accounts a ON a.account_id = t.account_id
)
SELECT
  cycle_ref AS month_ref,
  account_id,
  ROUND(SUM(CASE WHEN amount_cents < 0 THEN ABS(amount_cents) ELSE 0 END) / 100.0, 2) AS total_charges,
  ROUND(SUM(CASE WHEN payment_status = 'pending' THEN ABS(amount_cents) ELSE 0 END) / 100.0, 2) AS open_amount,
  ROUND(SUM(CASE WHEN payment_status = 'installment' THEN ABS(amount_cents) ELSE 0 END) / 100.0, 2) AS installments_future,
  COUNT(CASE WHEN amount_cents < 0 THEN 1 END) AS transaction_count,
  SUM(CASE WHEN payment_status = 'pending' THEN ABS(amount_cents) ELSE 0 END) AS open_amount_cents
FROM cycles
WHERE account_type = 'credit'
  AND COALESCE(category_id, '') NOT IN (SELECT category_id FROM internal_categories)
GROUP BY 1, 2;

CREATE VIEW v_card_open_now AS
WITH reportable AS (
  SELECT
    t.transaction_id,
    t.transaction_date,
    t.amount,
    t.amount_cents,
    t.account_id,
    t.payment_status,
    t.category_id,
    t.source
  FROM transactions t
  WHERE NOT (
    t.source = 'legacy'
    AND t.transaction_id LIKE 'manual_%'
    AND EXISTS (
      SELECT 1
      FROM transactions p
      WHERE p.source = 'pluggy'
        AND p.account_id = t.account_id
        AND p.amount_cents = t.amount_cents
        AND p.transaction_date BETWEEN (t.transaction_date - 7) AND (t.transaction_date + 7)
    )
  )
  AND NOT (
    t.source = 'ofx'
    AND EXISTS (
      SELECT 1
      FROM transactions p
      WHERE p.source = 'pluggy'
        AND COALESCE(p.account_id, '') = COALESCE(t.account_id, '')
        AND p.amount_cents = t.amount_cents
        AND p.transaction_date = t.transaction_date
        AND LOWER(TRIM(p.raw_description)) = LOWER(TRIM(t.raw_description))
    )
  )
),
cycles AS (
  SELECT
    t.transaction_id,
    t.transaction_date,
    t.amount,
    t.amount_cents,
    t.account_id,
    t.payment_status,
    t.category_id,
    a.account_type,
    CASE
      WHEN COALESCE(a.metadata_json ->> 'billing_closing_day', '') = ''
        THEN to_char(t.transaction_date, 'YYYY-MM')
      WHEN EXTRACT(DAY FROM t.transaction_date)::int
           < (a.metadata_json ->> 'billing_closing_day')::int
        THEN to_char(t.transaction_date, 'YYYY-MM')
      ELSE to_char(
        date_trunc('month', t.transaction_date) + INTERVAL '1 month',
        'YYYY-MM'
      )
    END AS cycle_ref
  FROM reportable t
  JOIN accounts a ON a.account_id = t.account_id
),
card_summary AS (
  SELECT
    cycle_ref AS month_ref,
    account_id,
    ROUND(SUM(CASE WHEN amount_cents < 0 THEN ABS(amount_cents) ELSE 0 END) / 100.0, 2) AS total_charges,
    ROUND(SUM(CASE WHEN payment_status = 'pending' THEN ABS(amount_cents) ELSE 0 END) / 100.0, 2) AS open_amount,
    ROUND(SUM(CASE WHEN payment_status = 'installment' THEN ABS(amount_cents) ELSE 0 END) / 100.0, 2) AS installments_future,
    COUNT(CASE WHEN amount_cents < 0 THEN 1 END) AS transaction_count,
    SUM(CASE WHEN payment_status = 'pending' THEN ABS(amount_cents) ELSE 0 END) AS open_amount_cents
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
  WHERE open_amount_cents > 0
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
