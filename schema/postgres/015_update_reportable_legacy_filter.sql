-- Migration 015: update the reportable transactions legacy filter.
-- Mirrors schema/sqlite/015_update_reportable_legacy_filter.sql.
--
-- Postgres uses CREATE OR REPLACE so the reporting views that depend on
-- v_transactions_reportable stay in place while its definition is refreshed.

CREATE OR REPLACE VIEW v_transactions_reportable AS
WITH effective AS (
  SELECT
    transaction_id,
    account_id,
    transaction_date,
    description,
    amount,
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
      WHEN category_id LIKE 'receitas%' OR category_id = 'salario' OR amount > 0 THEN '💰'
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
            WHEN category_id LIKE 'receitas%' OR category_id = 'salario' OR amount > 0 THEN '💰'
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
            WHEN category_id LIKE 'receitas%' OR category_id = 'salario' OR amount > 0 THEN '💰'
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
            WHEN category_id LIKE 'receitas%' OR category_id = 'salario' OR amount > 0 THEN '💰'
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
      AND p.amount = t.amount
      AND p.transaction_date BETWEEN (t.transaction_date - INTERVAL '7 day') AND (t.transaction_date + INTERVAL '7 day')
  )
);
