-- Migration 024: move `moradia:streaming` → `assinaturas:streaming`.
-- Mirrors schema/sqlite/024_streaming_to_assinaturas.sql.
--
-- 1. Inserts `assinaturas:streaming` if missing (idempotent).
-- 2. Re-routes all transactions, forecasts and budgets from
--    `moradia:streaming` → `assinaturas:streaming`.
-- 3. Drops the now-empty `moradia:streaming` category row if it exists.
--
-- Rules table is NOT touched: rules persist the human label and slugify at
-- apply time.

INSERT INTO categories (
  category_id, name, parent_category_id, metadata_json, actor_id, updated_at
) VALUES (
  'assinaturas:streaming',
  'Streaming',
  'assinaturas',
  '{}'::jsonb,
  'migration:024',
  '2026-05-18T00:00:00+00:00'
)
ON CONFLICT (category_id) DO NOTHING;

UPDATE transactions
SET category_id = 'assinaturas:streaming'
WHERE category_id = 'moradia:streaming';

UPDATE forecast
SET category_id = 'assinaturas:streaming'
WHERE category_id = 'moradia:streaming';

UPDATE category_budgets
SET category_id = 'assinaturas:streaming'
WHERE category_id = 'moradia:streaming';

DELETE FROM categories
WHERE category_id = 'moradia:streaming';
