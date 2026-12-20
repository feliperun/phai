-- Migration 038: fold the ofx-vs-pluggy dedup into v_transactions_reportable.
-- Mirrors schema/sqlite/038_reportable_ofx_dedup.sql.
--
-- The ofx-shadowed-by-pluggy dedup previously lived only in Rust report
-- code, a second source of truth outside the view chain. Moving the dedup
-- into the base v_transactions_reportable view makes EVERY downstream view
-- (v_transactions_cashbasis, v_cashflow, v_monthly_spend, v_card_summary)
-- and every report read one deduped source.
--
-- A row from an OFX import is dropped when a Pluggy row exists for the same
-- (transaction_date, account_id, amount_cents, normalised raw_description) —
-- Pluggy is the canonical source. The pre-existing legacy-manual dedup is
-- preserved. Both dedups use LEFT JOIN anti-joins, not correlated EXISTS.
--
-- Postgres note: v_transactions_reportable and v_transactions_cashbasis are
-- computed directly from `transactions` (as in migrations 028/029/033) so
-- earlier migrations that drop/recreate dependent views remain replayable.
-- CREATE OR REPLACE keeps their dependents in place while refreshing the
-- definitions.

CREATE OR REPLACE VIEW v_transactions_reportable AS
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
LEFT JOIN (
  SELECT account_id, amount_cents, transaction_date, 1 AS matched
  FROM effective
  WHERE source = 'pluggy'
) legacy_match
  ON t.source = 'legacy'
  AND t.transaction_id LIKE 'manual_%'
  AND legacy_match.account_id = t.account_id
  AND legacy_match.amount_cents = t.amount_cents
  AND legacy_match.transaction_date
        BETWEEN (t.transaction_date - 7) AND (t.transaction_date + 7)
LEFT JOIN (
  SELECT
    COALESCE(account_id, '') AS account_key,
    amount_cents,
    transaction_date,
    LOWER(TRIM(raw_description)) AS desc_key,
    1 AS matched
  FROM effective
  WHERE source = 'pluggy'
) ofx_match
  ON t.source = 'ofx'
  AND ofx_match.account_key = COALESCE(t.account_id, '')
  AND ofx_match.amount_cents = t.amount_cents
  AND ofx_match.transaction_date = t.transaction_date
  AND ofx_match.desc_key = LOWER(TRIM(t.raw_description))
WHERE legacy_match.matched IS NULL
  AND ofx_match.matched IS NULL;

CREATE OR REPLACE VIEW v_transactions_cashbasis AS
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
LEFT JOIN (
  SELECT account_id, amount_cents, transaction_date, 1 AS matched
  FROM effective
  WHERE source = 'pluggy'
) legacy_match
  ON t.source = 'legacy'
  AND t.transaction_id LIKE 'manual_%'
  AND legacy_match.account_id = t.account_id
  AND legacy_match.amount_cents = t.amount_cents
  AND legacy_match.transaction_date
        BETWEEN (t.transaction_date - 7) AND (t.transaction_date + 7)
LEFT JOIN (
  SELECT
    COALESCE(account_id, '') AS account_key,
    amount_cents,
    transaction_date,
    LOWER(TRIM(raw_description)) AS desc_key,
    1 AS matched
  FROM effective
  WHERE source = 'pluggy'
) ofx_match
  ON t.source = 'ofx'
  AND ofx_match.account_key = COALESCE(t.account_id, '')
  AND ofx_match.amount_cents = t.amount_cents
  AND ofx_match.transaction_date = t.transaction_date
  AND ofx_match.desc_key = LOWER(TRIM(t.raw_description))
WHERE legacy_match.matched IS NULL
  AND ofx_match.matched IS NULL;
