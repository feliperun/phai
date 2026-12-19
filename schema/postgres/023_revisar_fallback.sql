-- Migration 023: introduce `_revisar` as the canonical fallback category.
-- Mirrors schema/sqlite/023_revisar_fallback.sql.
--
-- 1. Inserts the `_revisar` category row (idempotent on re-run).
-- 2. Re-routes existing fallback rows from `outros:geral` to `_revisar`.
--    Rows where `outros:geral` was a deliberate manual classification keep it.
-- 3. v_uncategorized stays unchanged: it already catches both
--    `category_id IS NULL` and `category_source IN ('unclassified', 'fallback')`.

INSERT INTO categories (
  category_id, name, parent_category_id, metadata_json, actor_id, updated_at
) VALUES (
  '_revisar',
  'Revisar',
  NULL,
  '{"reserved": true, "purpose": "fallback bucket — needs triage"}'::jsonb,
  'migration:023',
  '2026-05-18T00:00:00+00:00'
)
ON CONFLICT (category_id) DO NOTHING;

UPDATE transactions
SET category_id = '_revisar'
WHERE category_source = 'fallback'
  AND category_id = 'outros:geral';
