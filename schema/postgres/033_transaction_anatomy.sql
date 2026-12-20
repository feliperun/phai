-- Migration 033: transaction anatomy redesign.
-- Mirrors schema/sqlite/033_transaction_anatomy.sql.
--
-- Split the old overloaded `description`/`context` pair into:
--   raw_description   original bank/Pluggy text, queryable and stable
--   description       short human description of what was bought
--   merchant_name     cleaned merchant name
--   purpose           optional human intent/context
--   classifier_trace  technical trace from rules/enrichment
--
-- Postgres can rename the column and alter nullability in place, so this
-- migration avoids the SQLite table rebuild. The split is guarded by the
-- existence of `raw_description` so repeat migrate runs do not overwrite
-- data that the application has written since the first run.
--
-- Semantic reporting views are recreated afterwards, reading from the new
-- anatomy columns. As in migrations 028/029, v_transactions_reportable is
-- computed directly from `transactions` and v_card_open_now is inlined from
-- base tables so earlier drop/recreate migrations remain replayable.

DROP VIEW IF EXISTS v_card_open_now;
DROP VIEW IF EXISTS v_card_summary;
DROP VIEW IF EXISTS v_forecast_vs_actual;
DROP VIEW IF EXISTS v_cashflow;
DROP VIEW IF EXISTS v_monthly_spend;
DROP VIEW IF EXISTS v_daily_pulse;
DROP VIEW IF EXISTS v_uncategorized;
DROP VIEW IF EXISTS v_transactions_reportable;
DROP VIEW IF EXISTS v_transactions_effective;

DO $$
DECLARE
  has_anatomy boolean;
BEGIN
  SELECT EXISTS (
    SELECT 1
    FROM information_schema.columns
    WHERE table_schema = current_schema()
      AND table_name = 'transactions'
      AND column_name = 'raw_description'
  ) INTO has_anatomy;

  IF NOT has_anatomy THEN
    -- First run: move the old `description` text to `raw_description` and
    -- introduce the new nullable `description` column.
    IF EXISTS (
      SELECT 1
      FROM information_schema.columns
      WHERE table_schema = current_schema()
        AND table_name = 'transactions'
        AND column_name = 'description'
    ) THEN
      ALTER TABLE transactions RENAME COLUMN description TO raw_description;
    END IF;

    ALTER TABLE transactions ADD COLUMN IF NOT EXISTS description TEXT;
    ALTER TABLE transactions ADD COLUMN IF NOT EXISTS merchant_name TEXT;
    ALTER TABLE transactions ADD COLUMN IF NOT EXISTS purpose TEXT;
    ALTER TABLE transactions ADD COLUMN IF NOT EXISTS classifier_trace TEXT;

    ALTER TABLE transactions ALTER COLUMN raw_description SET DEFAULT '';
    UPDATE transactions SET raw_description = '' WHERE raw_description IS NULL;
    ALTER TABLE transactions ALTER COLUMN raw_description SET NOT NULL;

    UPDATE transactions
    SET description = CASE
          WHEN source = 'pluggy' THEN NULL
          ELSE raw_description
        END,
        classifier_trace = context;
  ELSE
    -- Repeat run: keep existing anatomy data intact.
    ALTER TABLE transactions ADD COLUMN IF NOT EXISTS description TEXT;
    ALTER TABLE transactions ADD COLUMN IF NOT EXISTS merchant_name TEXT;
    ALTER TABLE transactions ADD COLUMN IF NOT EXISTS purpose TEXT;
    ALTER TABLE transactions ADD COLUMN IF NOT EXISTS classifier_trace TEXT;

    ALTER TABLE transactions ALTER COLUMN raw_description SET DEFAULT '';
    UPDATE transactions SET raw_description = '' WHERE raw_description IS NULL;
    ALTER TABLE transactions ALTER COLUMN raw_description SET NOT NULL;
    ALTER TABLE transactions ALTER COLUMN description DROP NOT NULL;
  END IF;
END
$$;

ALTER TABLE transactions ALTER COLUMN description DROP NOT NULL;

CREATE INDEX IF NOT EXISTS idx_transactions_date ON transactions(transaction_date);
CREATE INDEX IF NOT EXISTS idx_transactions_account ON transactions(account_id);
CREATE INDEX IF NOT EXISTS idx_transactions_category ON transactions(category_id);
CREATE INDEX IF NOT EXISTS idx_transactions_raw_description ON transactions(raw_description);

CREATE VIEW v_transactions_effective AS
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
FROM transactions;

-- Computed directly from transactions so v_transactions_effective can be
-- dropped/recreated by earlier migrations on replay.
CREATE VIEW v_transactions_reportable AS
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
  t.transaction_id,
  t.account_id,
  t.transaction_date,
  t.raw_description,
  t.description,
  t.merchant_name,
  t.purpose,
  t.amount,
  t.amount_cents,
  t.tx_type,
  t.category_id,
  t.category_source,
  t.context,
  t.classifier_trace,
  t.payment_status,
  t.source,
  t.actor_id,
  t.idempotency_key,
  t.metadata_json,
  t.created_at,
  t.updated_at,
  t.enrichment_attempted_at,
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

-- Inlined from base tables so earlier migrations that drop/recreate
-- v_transactions_reportable or v_card_summary remain replayable.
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
