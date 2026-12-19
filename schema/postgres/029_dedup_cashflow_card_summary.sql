-- Migration 029: route v_cashflow and v_card_summary through
-- v_transactions_reportable to honour the legacy/manual <-> Pluggy dedup
-- filter.
-- Mirrors schema/sqlite/029_dedup_cashflow_card_summary.sql.
--
-- Migration 028 rewrote these aggregates against `transactions` directly,
-- which is correct for exact-integer SUM but silently dropped the dedup
-- predicate that v_transactions_reportable enforces (manual_* legacy rows
-- shadowed by a Pluggy row within +/-7 days at the same account/cents).
-- The result was double-counting of shadowed expenses in cashflow totals
-- and credit-card charges. This migration restores the filter while
-- keeping the integer-cent aggregation.
--
-- v_card_open_now is rebuilt as well to keep the dependency chain
-- consistent. For Postgres replayability it is inlined from base tables
-- (including the dedup predicate) rather than selecting from
-- v_card_summary, because earlier migrations 012/014/019/020 drop and
-- recreate the summary/effective views on every migrate run.

DROP VIEW IF EXISTS v_card_open_now;
DROP VIEW IF EXISTS v_card_summary;
DROP VIEW IF EXISTS v_cashflow;

CREATE VIEW v_cashflow AS
SELECT
  to_char(transaction_date, 'YYYY-MM') AS month_ref,
  ROUND(SUM(
    CASE
      WHEN amount_cents > 0 AND COALESCE(category_id, '') <> 'cashback'
        THEN amount_cents
      ELSE 0
    END
  ) / 100.0, 2) AS income,
  ROUND(SUM(
    CASE
      WHEN amount_cents < 0 THEN ABS(amount_cents)
      ELSE 0
    END
  ) / 100.0, 2) AS expenses_gross,
  ROUND(SUM(
    CASE
      WHEN amount_cents > 0 AND COALESCE(category_id, '') = 'cashback'
        THEN amount_cents
      ELSE 0
    END
  ) / 100.0, 2) AS expense_reduction,
  ROUND(SUM(
    CASE
      WHEN amount_cents < 0 THEN ABS(amount_cents)
      ELSE 0
    END
  ) / 100.0, 2) AS expenses,
  ROUND(SUM(amount_cents) / 100.0, 2) AS net
FROM v_transactions_reportable
WHERE COALESCE(category_id, '') NOT IN (SELECT category_id FROM internal_categories)
GROUP BY 1;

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
           <= (a.metadata_json ->> 'billing_closing_day')::int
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
  SELECT t.*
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
           <= (a.metadata_json ->> 'billing_closing_day')::int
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
