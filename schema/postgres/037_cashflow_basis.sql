-- Migration 037: cash-flow basis canonical model (`cash_month`).
-- Mirrors schema/sqlite/037_cashflow_basis.sql. Postgres uses JSONB
-- extraction, to_char month bucketing, and native NUMERIC amounts.
--
-- Establishes a single canonical "cash month" per reportable transaction:
--   * non-card accounts: the transaction's own month — cash moves immediately;
--   * credit cards: the month the bill that CONTAINS the purchase is DUE/PAID,
--     derived from `billing_closing_day` (which cycle the purchase closes in)
--     plus `billing_due_day` (a one-month roll when the due day precedes the
--     closing day).
--
-- The credit-card bill payment transaction stays in `internal_categories`
-- (already excluded by every report view), so the exploded purchases replace
-- it without double counting.
--
-- v_cashflow and v_monthly_spend are redefined to group by cash_month
-- instead of the posting month. A charge dated on or after the closing day
-- belongs to the cycle that closes next month (the closing day is the first
-- day of the new cycle; the bank's OFX DTSTART is inclusive).
--
-- Postgres note: v_transactions_cashbasis computes the reportable filter
-- directly from `transactions`, like migrations 028/029/033, so earlier
-- migrations that drop and recreate v_transactions_reportable remain
-- replayable. Migration 038 refreshes this view with the ofx dedup.

DROP VIEW IF EXISTS v_cashflow;
DROP VIEW IF EXISTS v_monthly_spend;
DROP VIEW IF EXISTS v_transactions_cashbasis;

CREATE VIEW v_transactions_cashbasis AS
WITH effective AS (
  SELECT
    transaction_id,
    account_id,
    transaction_date,
    raw_description,
    description,
    merchant_name,
    purpose,
    amount,
    amount_cents,
    tx_type,
    category_id,
    category_source,
    context,
    classifier_trace,
    payment_status,
    source,
    actor_id,
    idempotency_key,
    metadata_json,
    created_at,
    updated_at,
    enrichment_attempted_at,
    CASE
      WHEN category_id LIKE 'receitas%' OR category_id = 'salario' OR amount_cents > 0 THEN '💰'
      WHEN category_id LIKE 'transfer%' THEN '🔁'
      WHEN category_id LIKE 'assinaturas%' THEN '🔂'
      WHEN category_id LIKE 'moradia%' OR category_id LIKE 'casa%' THEN '🏠'
      WHEN category_id LIKE 'alimentacao%' THEN '🍽️'
      WHEN category_id LIKE 'saude%' THEN '🩺'
      WHEN category_id LIKE 'transporte%' OR category_id LIKE 'mobilidade%' THEN '🚗'
      WHEN category_id LIKE 'educacao%' THEN '📚'
      WHEN category_id LIKE 'lazer%' THEN '🎉'
      WHEN category_id LIKE 'investimentos%' THEN '📈'
      WHEN category_id LIKE 'financeiro%' THEN '🧾'
      WHEN category_id IS NULL THEN '❓'
      ELSE '💸'
    END AS display_emoji,
    (
      CASE
        WHEN category_id LIKE 'receitas%' OR category_id = 'salario' OR amount_cents > 0 THEN '💰'
        WHEN category_id LIKE 'transfer%' THEN '🔁'
        WHEN category_id LIKE 'assinaturas%' THEN '🔂'
        WHEN category_id LIKE 'moradia%' OR category_id LIKE 'casa%' THEN '🏠'
        WHEN category_id LIKE 'alimentacao%' THEN '🍽️'
        WHEN category_id LIKE 'saude%' THEN '🩺'
        WHEN category_id LIKE 'transporte%' OR category_id LIKE 'mobilidade%' THEN '🚗'
        WHEN category_id LIKE 'educacao%' THEN '📚'
        WHEN category_id LIKE 'lazer%' THEN '🎉'
        WHEN category_id LIKE 'investimentos%' THEN '📈'
        WHEN category_id LIKE 'financeiro%' THEN '🧾'
        WHEN category_id IS NULL THEN '❓'
        ELSE '💸'
      END
    ) || ' ' || TRIM(COALESCE(NULLIF(description, ''), NULLIF(merchant_name, ''), raw_description)) AS display_label,
    CASE
      WHEN category_id IS NULL OR TRIM(category_id) = '' THEN '❓ sem categoria'
      ELSE
        (
          CASE
            WHEN category_id LIKE 'receitas%' OR category_id = 'salario' OR amount_cents > 0 THEN '💰'
            WHEN category_id LIKE 'transfer%' THEN '🔁'
            WHEN category_id LIKE 'assinaturas%' THEN '🔂'
            WHEN category_id LIKE 'moradia%' OR category_id LIKE 'casa%' THEN '🏠'
            WHEN category_id LIKE 'alimentacao%' THEN '🍽️'
            WHEN category_id LIKE 'saude%' THEN '🩺'
            WHEN category_id LIKE 'transporte%' OR category_id LIKE 'mobilidade%' THEN '🚗'
            WHEN category_id LIKE 'educacao%' THEN '📚'
            WHEN category_id LIKE 'lazer%' THEN '🎉'
            WHEN category_id LIKE 'investimentos%' THEN '📈'
            WHEN category_id LIKE 'financeiro%' THEN '🧾'
            ELSE '💸'
          END
        ) || ' ' || REPLACE(REPLACE(category_id, ':', ' > '), '-', ' ')
    END AS category_display
  FROM transactions
)
SELECT
  t.*,
  CASE
    WHEN a.account_type = 'credit'
         AND COALESCE(a.metadata_json ->> 'billing_closing_day', '') <> ''
    THEN to_char(
      date_trunc('month', t.transaction_date)
        + (
            (CASE
               WHEN EXTRACT(DAY FROM t.transaction_date)::int
                    >= (a.metadata_json ->> 'billing_closing_day')::int
               THEN 1 ELSE 0
             END)
            +
            (CASE
               WHEN COALESCE(a.metadata_json ->> 'billing_due_day', '') <> ''
                    AND (a.metadata_json ->> 'billing_due_day')::int
                        < (a.metadata_json ->> 'billing_closing_day')::int
               THEN 1 ELSE 0
             END)
          ) * INTERVAL '1 month',
      'YYYY-MM'
    )
    ELSE to_char(t.transaction_date, 'YYYY-MM')
  END AS cash_month
FROM effective t
LEFT JOIN accounts a ON a.account_id = t.account_id
WHERE NOT (
  t.source = 'legacy'
  AND t.transaction_id LIKE 'manual_%'
  AND EXISTS (
    SELECT 1
    FROM effective p
    WHERE p.source = 'pluggy'
      AND p.account_id = t.account_id
      AND p.amount_cents = t.amount_cents
      AND p.transaction_date BETWEEN (t.transaction_date - 7) AND (t.transaction_date + 7)
  )
);

CREATE VIEW v_monthly_spend AS
SELECT
  cash_month AS month_ref,
  COALESCE(category_id, 'sem-categoria') AS category_id,
  COALESCE(account_id, 'sem-conta') AS account_id,
  ROUND(SUM(ABS(amount_cents)) / 100.0, 2) AS expenses,
  COUNT(*) AS expense_count
FROM v_transactions_cashbasis
WHERE amount_cents < 0
  AND COALESCE(category_id, '') NOT IN (SELECT category_id FROM internal_categories)
GROUP BY 1, 2, 3;

CREATE VIEW v_cashflow AS
SELECT
  cash_month AS month_ref,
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
FROM v_transactions_cashbasis
WHERE COALESCE(category_id, '') NOT IN (SELECT category_id FROM internal_categories)
GROUP BY 1;
