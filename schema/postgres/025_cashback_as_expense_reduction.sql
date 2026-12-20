-- Migration 025: surface cashback as expense-reduction in v_cashflow.
-- Mirrors schema/sqlite/025_cashback_as_expense_reduction.sql.
--
-- Cashback events arrive from Pluggy as positive amounts on the credit
-- account. Before this migration they fell into v_cashflow.income,
-- indistinguishable from a salary credit, which over-stated income and
-- under-stated effective spend. Cashback is a refund on past purchases,
-- not new money entering the system.
--
-- The model is: cashback is negative expense. v_cashflow gains an
-- `expense_reduction` column that sums cashback events separately;
-- `expenses` keeps the old gross contract for back-compat, and `income`
-- excludes the `cashback` category bucket. Postgres keeps native NUMERIC
-- output (matching the other Postgres reporting views) rather than the
-- SQLite TEXT casts.

DROP VIEW IF EXISTS v_cashflow;

CREATE VIEW v_cashflow AS
SELECT
  to_char(transaction_date, 'YYYY-MM') AS month_ref,
  ROUND(SUM(
    CASE
      WHEN amount > 0 AND COALESCE(category_id, '') <> 'cashback'
        THEN amount
      ELSE 0
    END
  ), 2) AS income,
  ROUND(SUM(
    CASE
      WHEN amount < 0 THEN ABS(amount)
      ELSE 0
    END
  ), 2) AS expenses_gross,
  ROUND(SUM(
    CASE
      WHEN amount > 0 AND COALESCE(category_id, '') = 'cashback'
        THEN amount
      ELSE 0
    END
  ), 2) AS expense_reduction,
  -- `expenses` keeps the old contract (gross expenses); callers that want
  -- the net should subtract expense_reduction.
  ROUND(SUM(
    CASE
      WHEN amount < 0 THEN ABS(amount)
      ELSE 0
    END
  ), 2) AS expenses,
  -- `net` is cashback-adjusted: income excludes cashback, expenses are
  -- gross, so net = income - (expenses - expense_reduction).
  ROUND(SUM(amount), 2) AS net
FROM transactions
WHERE COALESCE(category_id, '') NOT IN (SELECT category_id FROM internal_categories)
GROUP BY 1;
