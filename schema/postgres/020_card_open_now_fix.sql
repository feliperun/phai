-- Migration 020: fix v_card_open_now semantics.
-- Mirrors schema/sqlite/020_card_open_now_fix.sql.
--
-- The user-facing intent is "what do you owe right now?" — the most recent
-- CLOSED cycle that has an open balance, not the cycle still accruing
-- charges. The summary is inlined instead of selecting from v_card_summary so
-- earlier migrations that drop and recreate v_card_summary remain replayable.

DROP VIEW IF EXISTS v_card_open_now;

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
    ROUND(SUM(CASE WHEN payment_status IN ('pending', 'em_aberto', 'parcial') THEN ABS(amount::numeric) ELSE 0 END), 2) AS open_amount,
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
  cs.transaction_count
FROM card_summary cs
JOIN latest_open lo
  ON lo.account_id = cs.account_id
  AND lo.month_ref = cs.month_ref;
