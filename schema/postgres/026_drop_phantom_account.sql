-- Migration 026: delete the phantom empty-id row in `accounts`.
-- Mirrors schema/sqlite/026_drop_phantom_account.sql.
--
-- The legacy CSV importer used to emit a registry entry with account_id = ''
-- whenever the source CSV had a blank-id line, and the bundle then upserted
-- that row into `accounts`. The bug is fixed in the importer, but the
-- artefact persists in databases that ran an import before the fix.
--
-- The phantom has no transactions pointing at it, so dropping it is safe.
-- The DELETE is restricted to the exact legacy-signature row (empty id,
-- owner and label, metadata source `legacy_accounts_csv`) so a legitimate
-- manually-created row is never touched. Idempotent: a repeat run deletes
-- zero rows.

DELETE FROM accounts
WHERE account_id = ''
  AND COALESCE(owner, '') = ''
  AND COALESCE(label, '') = ''
  AND metadata_json ->> 'source' = 'legacy_accounts_csv';
