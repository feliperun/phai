-- Migration 022: collapse `---` (triple-dash) category slugs to `-`.
-- Mirrors schema/sqlite/022_consolidate_slug_dashes.sql.
--
-- Purely a data fix. Rewrite references (transactions / forecast / budgets)
-- before touching the categories PKs so references never dangle.

UPDATE transactions
SET category_id = REPLACE(category_id, '---', '-')
WHERE category_id LIKE '%---%';

UPDATE forecast
SET category_id = REPLACE(category_id, '---', '-')
WHERE category_id LIKE '%---%';

UPDATE category_budgets
SET category_id = REPLACE(category_id, '---', '-')
WHERE category_id LIKE '%---%';

UPDATE category_budgets
SET subcategory_id = REPLACE(subcategory_id, '---', '-')
WHERE subcategory_id LIKE '%---%';

UPDATE internal_categories
SET category_id = REPLACE(category_id, '---', '-')
WHERE category_id LIKE '%---%';

-- Drop categories rows that have a `---` slug AND a canonical `-` twin
-- already present. References were retargeted above, so this DELETE is safe.
DELETE FROM categories
WHERE category_id LIKE '%---%'
  AND EXISTS (
    SELECT 1 FROM categories c2
    WHERE c2.category_id = REPLACE(categories.category_id, '---', '-')
  );

-- For categories where only the `---` variant existed, rename it in place.
UPDATE categories
SET category_id = REPLACE(category_id, '---', '-')
WHERE category_id LIKE '%---%';

-- Same for parent_category_id (categories can self-reference).
UPDATE categories
SET parent_category_id = REPLACE(parent_category_id, '---', '-')
WHERE parent_category_id LIKE '%---%';
