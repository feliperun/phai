-- Migration 019: redefine v_card_summary to bucket by billing cycle, not calendar month.
-- Mirrors schema/sqlite/019_card_billing_cycle.sql using Postgres JSONB
-- extraction, to_char date bucketing, and native NUMERIC amounts.
--
-- A credit-card purchase on day D for an account with billing_closing_day = C
-- belongs to the bill that CLOSES on the next C-th day after D:
--   - if D <= C, the purchase lands on the bill closing this month (cycle_ref = this month)
--   - if D > C,  the purchase lands on the bill closing next month (cycle_ref = next month)
--
-- Accounts whose metadata_json has no billing_closing_day (corporate
-- meal-voucher cards that bill differently) fall back to the calendar month.
-- Internal-category exclusion reads from the internal_categories table.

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
  ROUND(SUM(CASE WHEN payment_status IN ('pending', 'em_aberto', 'parcial') THEN ABS(amount::numeric) ELSE 0 END), 2) AS open_amount,
  COUNT(CASE WHEN amount < 0 THEN 1 END) AS transaction_count
FROM cycles
WHERE account_type = 'credit'
  AND COALESCE(category_id, '') NOT IN (SELECT category_id FROM internal_categories)
GROUP BY 1, 2;

-- v_card_open_now is introduced separately in migration 020.
