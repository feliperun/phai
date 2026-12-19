-- Migration 009: fix remaining credit-card transactions with wrong sign.
-- Mirrors schema/sqlite/009_fix_remaining_credit_card_sign.sql. Migration 007
-- only caught tx_type='debit'. Some Pluggy transactions arrived without a type
-- field, so tx_type was inferred as 'credit' from the positive amount -- but
-- they are actually purchases. Negate all positive amounts on credit accounts
-- except genuine credits (cashback, refunds).

UPDATE transactions
SET amount = -amount,
    tx_type = 'debit',
    updated_at = now()
WHERE account_id IN (
    SELECT account_id FROM accounts WHERE account_type = 'credit'
)
AND amount > 0
AND COALESCE(category_id, '') NOT IN ('credit-card-payment', 'cashback', 'refund');
