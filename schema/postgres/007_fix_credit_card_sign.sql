-- Migration 007: fix credit-card debit sign.
-- Mirrors schema/sqlite/007_fix_credit_card_sign.sql. Pluggy returns
-- credit-card purchases with positive amounts; normalize to negative so the
-- invariant "negative = expense" holds. Amount is native NUMERIC here.

UPDATE transactions
SET amount = -amount,
    updated_at = now()
WHERE account_id IN (
    SELECT account_id FROM accounts WHERE account_type = 'credit'
)
AND tx_type = 'debit'
AND amount > 0;
