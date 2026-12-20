-- Migration 028: rewrite views to use amount_cents for exact decimal math.
-- Mirrors schema/sqlite/028_amount_cents_views.sql.
--
-- ADR-0003 requires decimal-precise aggregation. The integer `amount_cents`
-- column from migration 027 lets every aggregation SUM exact integer cents
-- and divide by 100.0 only at the end.
--
-- Views rewritten:
--   v_transactions_effective  — adds amount_cents column to projection
--   v_transactions_reportable — amount_cents comparison (was amount =)
--   v_monthly_spend           — SUM(ABS(amount_cents)) / 100.0
--   v_cashflow                — all aggregations via amount_cents
--   v_forecast_vs_actual      — actual_total via SUM(ABS(amount_cents))
--   v_card_summary            — aggregations via amount_cents + open_amount_cents
--   v_card_open_now           — open_amount_cents > 0
--   v_daily_pulse, v_uncategorized — passthrough (rebuild for dependency chain)
--
-- Postgres-specific notes:
-- - v_transactions_reportable computes its effective columns directly from
--   `transactions` (as in migration 014) rather than depending on
--   v_transactions_effective, so earlier migrations that drop and recreate
--   v_transactions_effective remain replayable.
-- - v_card_open_now is inlined from base tables rather than selecting from
--   v_card_summary, so migrations 012/014/019/020 that drop and recreate the
--   summary view remain replayable on repeated migrate runs.
-- - Output column names match the SQLite views; amounts stay native NUMERIC
--   as in the other Postgres reporting views.

-- Tear down in dependency order (leaf views first).
DROP VIEW IF EXISTS v_card_open_now;
DROP VIEW IF EXISTS v_card_summary;
DROP VIEW IF EXISTS v_forecast_vs_actual;
DROP VIEW IF EXISTS v_cashflow;
DROP VIEW IF EXISTS v_monthly_spend;
DROP VIEW IF EXISTS v_daily_pulse;
DROP VIEW IF EXISTS v_uncategorized;
DROP VIEW IF EXISTS v_transactions_reportable;
DROP VIEW IF EXISTS v_transactions_effective;

-- 1. v_transactions_effective — add amount_cents to projection.
CREATE VIEW v_transactions_effective AS
SELECT
  transaction_id,
  account_id,
  transaction_date,
  description,
  amount,
  amount_cents,
  tx_type,
  category_id,
  category_source,
  context,
  payment_status,
  source,
  actor_id,
  idempotency_key,
  metadata_json,
  created_at,
  updated_at,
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
  CASE
    WHEN TRIM(COALESCE(context, '')) <> '' THEN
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
      ) || ' ' || TRIM(context)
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
          WHEN category_id IS NULL THEN '❓'
          ELSE '💸'
        END
      ) || ' ' || TRIM(description)
  END AS display_label,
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
FROM transactions;

-- 2. v_transactions_reportable — exact cents comparison.
-- Computed directly from transactions so v_transactions_effective can be
-- dropped/recreated on replay.
CREATE VIEW v_transactions_reportable AS
WITH effective AS (
  SELECT
    transaction_id,
    account_id,
    transaction_date,
    description,
    amount,
    amount_cents,
    tx_type,
    category_id,
    category_source,
    context,
    payment_status,
    source,
    actor_id,
    idempotency_key,
    metadata_json,
    created_at,
    updated_at,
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
    CASE
      WHEN TRIM(COALESCE(context, '')) <> '' THEN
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
        ) || ' ' || TRIM(context)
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
            WHEN category_id IS NULL THEN '❓'
            ELSE '💸'
          END
        ) || ' ' || TRIM(description)
    END AS display_label,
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
  t.transaction_id,
  t.account_id,
  t.transaction_date,
  t.description,
  t.amount,
  t.amount_cents,
  t.tx_type,
  t.category_id,
  t.category_source,
  t.context,
  t.payment_status,
  t.source,
  t.actor_id,
  t.idempotency_key,
  t.metadata_json,
  t.created_at,
  t.updated_at,
  t.display_emoji,
  t.display_label,
  t.category_display
FROM effective t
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

-- 3. v_daily_pulse — passthrough.
CREATE VIEW v_daily_pulse AS
SELECT
  transaction_id,
  transaction_date,
  display_label AS description,
  amount,
  category_id,
  source,
  payment_status,
  account_id
FROM v_transactions_reportable
ORDER BY transaction_date DESC, updated_at DESC;

-- 4. v_monthly_spend — integer-cent SUM.
CREATE VIEW v_monthly_spend AS
SELECT
  to_char(transaction_date, 'YYYY-MM') AS month_ref,
  COALESCE(category_id, 'sem-categoria') AS category_id,
  COALESCE(account_id, 'sem-conta') AS account_id,
  ROUND(SUM(ABS(amount_cents)) / 100.0, 2) AS expenses,
  COUNT(*) AS expense_count
FROM v_transactions_reportable
WHERE amount_cents < 0
  AND COALESCE(category_id, '') NOT IN (SELECT category_id FROM internal_categories)
GROUP BY 1, 2, 3;

-- 5. v_cashflow — all aggregations via amount_cents.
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
FROM transactions
WHERE COALESCE(category_id, '') NOT IN (SELECT category_id FROM internal_categories)
GROUP BY 1;

-- 6. v_forecast_vs_actual — exact actual_total from cents.
-- forecast.amount has no amount_cents companion (small curated table); the
-- variance expression still subtracts the exact numeric actual_total.
CREATE VIEW v_forecast_vs_actual AS
WITH monthly_actuals AS (
  SELECT
    to_char(transaction_date, 'YYYY-MM') AS month_ref,
    COALESCE(account_id, '') AS account_id,
    COALESCE(category_id, '') AS category_id,
    ROUND(SUM(ABS(amount_cents)) / 100.0, 2) AS actual_total
  FROM v_transactions_reportable
  WHERE amount_cents < 0
    AND COALESCE(category_id, '') NOT IN (SELECT category_id FROM internal_categories)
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
  ROUND(f.amount - COALESCE(ma.actual_total, 0), 2) AS variance,
  f.status
FROM forecast f
LEFT JOIN monthly_actuals ma
  ON ma.month_ref = COALESCE(to_char(f.due_date, 'YYYY-MM'), to_char(f.created_at, 'YYYY-MM'))
  AND ma.account_id = COALESCE(f.account_id, '')
  AND ma.category_id = COALESCE(f.category_id, '');

-- 7. v_card_summary — integer-cent aggregations + open_amount_cents.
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
  FROM transactions t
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

-- 8. v_card_open_now — exact cents comparison, inlined from base tables so
-- earlier drop/recreate migrations remain replayable.
CREATE VIEW v_card_open_now AS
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
  FROM transactions t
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

-- 9. v_uncategorized — passthrough, rebuilt for dependency chain.
CREATE VIEW v_uncategorized AS
SELECT
  transaction_id,
  transaction_date,
  display_label AS description,
  amount,
  account_id,
  category_source,
  payment_status,
  source
FROM v_transactions_reportable
WHERE category_id IS NULL
   OR category_source IN ('unclassified', 'fallback');
