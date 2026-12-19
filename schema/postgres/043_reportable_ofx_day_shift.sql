-- Migration 043: an OFX row one day off its Pluggy twin is still a duplicate.
-- Mirrors schema/sqlite/043_reportable_ofx_day_shift.sql.
--
-- OFX statements and Pluggy disagree by a day on some postings (the bank's
-- statement date vs. Pluggy's UTC timestamp), so migration 038's exact-date
-- anti-join kept those OFX rows and reports counted the purchase twice. The
-- OFX dedup now matches a Pluggy row with the same account, amount_cents and
-- normalised raw_description dated within one day. The posted-installment
-- dedup introduced by migration 042 is preserved; everything else is
-- unchanged. This mirrors the SQLite anti-join using native Postgres JSONB
-- extraction and DATE arithmetic.
--
-- Postgres note: v_transactions_reportable, v_transactions_cashbasis and
-- v_card_open_now are computed directly from `transactions` (with the effective
-- display columns inlined) so earlier migrations that drop/recreate dependent
-- views remain replayable on repeated migrate runs. Nothing is deleted from
-- `transactions`.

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
  AND ofx_match.transaction_date BETWEEN (t.transaction_date - 1) AND (t.transaction_date + 1)
  AND ofx_match.desc_key = LOWER(TRIM(t.raw_description))
LEFT JOIN (
  SELECT
    COALESCE(account_id, '') AS account_key,
    amount_cents,
    transaction_date,
    LOWER(TRIM(raw_description)) AS desc_key,
    metadata_json #>> '{raw,creditCardMetadata,installmentNumber}' AS installment_number,
    metadata_json #>> '{raw,creditCardMetadata,totalInstallments}' AS installment_total,
    1 AS matched
  FROM effective
  WHERE source = 'pluggy'
    AND metadata_json #>> '{raw,creditCardMetadata,billId}' IS NOT NULL
    AND metadata_json #>> '{raw,creditCardMetadata,installmentNumber}' IS NOT NULL
) posted_match
  ON t.source = 'pluggy'
  AND t.metadata_json #>> '{raw,creditCardMetadata,billId}' IS NULL
  AND posted_match.installment_number = t.metadata_json #>> '{raw,creditCardMetadata,installmentNumber}'
  AND posted_match.installment_total = t.metadata_json #>> '{raw,creditCardMetadata,totalInstallments}'
  AND posted_match.account_key = COALESCE(t.account_id, '')
  AND posted_match.amount_cents = t.amount_cents
  AND posted_match.desc_key = LOWER(TRIM(t.raw_description))
  AND ABS(posted_match.transaction_date - t.transaction_date) <= 40
WHERE legacy_match.matched IS NULL
  AND ofx_match.matched IS NULL
  AND posted_match.matched IS NULL;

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
  AND ofx_match.transaction_date BETWEEN (t.transaction_date - 1) AND (t.transaction_date + 1)
  AND ofx_match.desc_key = LOWER(TRIM(t.raw_description))
LEFT JOIN (
  SELECT
    COALESCE(account_id, '') AS account_key,
    amount_cents,
    transaction_date,
    LOWER(TRIM(raw_description)) AS desc_key,
    metadata_json #>> '{raw,creditCardMetadata,installmentNumber}' AS installment_number,
    metadata_json #>> '{raw,creditCardMetadata,totalInstallments}' AS installment_total,
    1 AS matched
  FROM effective
  WHERE source = 'pluggy'
    AND metadata_json #>> '{raw,creditCardMetadata,billId}' IS NOT NULL
    AND metadata_json #>> '{raw,creditCardMetadata,installmentNumber}' IS NOT NULL
) posted_match
  ON t.source = 'pluggy'
  AND t.metadata_json #>> '{raw,creditCardMetadata,billId}' IS NULL
  AND posted_match.installment_number = t.metadata_json #>> '{raw,creditCardMetadata,installmentNumber}'
  AND posted_match.installment_total = t.metadata_json #>> '{raw,creditCardMetadata,totalInstallments}'
  AND posted_match.account_key = COALESCE(t.account_id, '')
  AND posted_match.amount_cents = t.amount_cents
  AND posted_match.desc_key = LOWER(TRIM(t.raw_description))
  AND ABS(posted_match.transaction_date - t.transaction_date) <= 40
WHERE legacy_match.matched IS NULL
  AND ofx_match.matched IS NULL
  AND posted_match.matched IS NULL;

CREATE OR REPLACE VIEW v_card_open_now AS
WITH reportable AS (
  SELECT
    t.transaction_id,
    t.transaction_date,
    t.raw_description,
    t.amount,
    t.amount_cents,
    t.account_id,
    t.payment_status,
    t.category_id,
    t.source,
    t.metadata_json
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
        AND p.transaction_date BETWEEN (t.transaction_date - 1) AND (t.transaction_date + 1)
        AND LOWER(TRIM(p.raw_description)) = LOWER(TRIM(t.raw_description))
    )
  )
  AND NOT (
    t.source = 'pluggy'
    AND t.metadata_json #>> '{raw,creditCardMetadata,billId}' IS NULL
    AND EXISTS (
      SELECT 1
      FROM transactions p
      WHERE p.source = 'pluggy'
        AND p.metadata_json #>> '{raw,creditCardMetadata,billId}' IS NOT NULL
        AND p.metadata_json #>> '{raw,creditCardMetadata,installmentNumber}'
            = t.metadata_json #>> '{raw,creditCardMetadata,installmentNumber}'
        AND p.metadata_json #>> '{raw,creditCardMetadata,totalInstallments}'
            = t.metadata_json #>> '{raw,creditCardMetadata,totalInstallments}'
        AND COALESCE(p.account_id, '') = COALESCE(t.account_id, '')
        AND p.amount_cents = t.amount_cents
        AND LOWER(TRIM(p.raw_description)) = LOWER(TRIM(t.raw_description))
        AND ABS(p.transaction_date - t.transaction_date) <= 40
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
