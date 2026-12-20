# Runbook: importing the BigQuery data into Postgres

This is the operator runbook for moving the household's BigQuery dataset into
the Postgres database that becomes phai's only persistence. It follows the
rollout in [the postgres-port spec](../specs/postgres-port/SPEC.md) and the
single-persistence decision in [ADR-0043](../adr/0043-postgres-only-persistence.md).

The importer reads the configured BigQuery dataset through a read-only source,
copies every mapped table in foreign-key order, and verifies row counts, sorted
primary-key hashes and per-month/per-account money totals. It refuses a source
column with no declared destination, refuses a target schema that is not at the
latest migration, never writes to BigQuery, and reports target-only rows
without deleting them. Output shows only counts, sums, hashes and masked
connection URLs.

Use synthetic placeholders below in notes and tickets; never paste real account
labels, balances or credentials into a report.

## 0. Before touching anything

1. Back up every runtime config directory used by the household installs
   (`~/.config/phai/` and the legacy `~/.config/finance-os/` if present, plus
   the corresponding data directories). Keep the BigQuery dataset untouched.
   Deleting BigQuery later is a separate decision of the owner.
2. Make sure the operator shell has a phai config with the BigQuery project id,
   dataset id and service-account path that the import should read. The target
   database is passed separately with `--to` or `PHAI_DATABASE_URL`.

## 1. Create the Postgres database and migrate

On the household server's PostgreSQL 17 cluster, create the `phai` database and
the roles used by phai (for example an owner role and an application role).
Then apply the migrations with the Postgres configuration:

```bash
export PHAI_CONFIG_DIR="$HOME/.config/phai"
export PHAI_DATABASE_URL='postgres://phai_app:REPLACE_WITH_SECRET@db-host.internal:5432/phai'

# Configure the install to use the Postgres target (keeps the BigQuery project,
# dataset and service-account path in the same config for the import step).
phai auth setup --backend postgres --actor-id <actor-id> \
  --database-url "$PHAI_DATABASE_URL"

phai admin migrate
```

`phai admin migrate` is idempotent. The target must reach the latest Postgres
migration before the importer will write; an older target is refused.

The import command resolves its target from `--to` first, then
`PHAI_DATABASE_URL`. The password is masked in every line of output.

## 2. Check the source columns

Run the live column check first. It reads only the source's table and column
lists and refuses to continue when a live BigQuery column is absent from the
declared mapping:

```bash
phai admin import-bigquery --check
```

A clean check ends with:

```
check ok: colunas vivas da origem cobertas pelo mapeamento
```

If it refuses, the error names the table and the uncovered column. Add the
mapping in code (or remove the unexpected column only when the owner confirms
it is safe) before going on; do not bypass the check.

## 3. Dry-run the import

The dry run validates the same live columns, prints the per-table plan and row
counts, and writes nothing:

```bash
phai admin import-bigquery --dry-run --to "$PHAI_DATABASE_URL"
```

Its output has this shape (numbers are synthetic placeholders):

```
dry-run target=postgres://phai_app:***@db-host.internal:5432/phai tables=<n> (nenhuma escrita)
table=accounts rows=<n> columns=<n> dropped=0
table=transactions rows=<n> columns=<n> dropped=1
...
dry-run total_rows=<n> nenhuma escrita
```

Review the counts against the BigQuery dataset. `dropped` columns are the
declared, documented drops in the mapping (for example `amount_cents`, which
Postgres derives), not silent omissions.

## 4. Run the import and read the verification

```bash
phai admin import-bigquery --to "$PHAI_DATABASE_URL"
```

The command prints one `imported table=...` line per table, a total line, and
then a verification line per table. The verification runs again automatically
at the end of the import, and the command exits non-zero when any table differs.
A clean run looks like this synthetic shape:

```
imported table=accounts rows=<n> batches=<n> inserted=<n> updated=0 unchanged=0 target_only=0
...
import total rows=<n> batches=<n> inserted=<n> updated=0 unchanged=0 target_only=0
verification target=postgres://phai_app:***@db-host.internal:5432/phai status=ok tables=<n> tables_with_differences=0
table=accounts status=ok rows=<n>/<n> key_hash=<sha256>/<sha256> diffs=none
table=transactions status=ok rows=<n>/<n> key_hash=<sha256>/<sha256> money_count=<n>/<n> money_cents=<cents>/<cents> diffs=none
...
```

A clean verification means:

- `status=ok` and `tables_with_differences=0` on the header line;
- every table line has `status=ok`, equal `rows=source/target` counts, equal
  `key_hash=source/target` hashes, and for money tables equal `money_count` and
  `money_cents`;
- no `diffs=` other than `none`.

Any difference prints `status=DIFF` and names the table and kind
(`row_count`, `primary_key_hash`, `money_count`, `money_sum`), and the command
exits non-zero. Do not switch installs until the owner reads the report and
confirms it is clean.

To re-check without writing anything, run:

```bash
phai admin import-bigquery --verify-only --to "$PHAI_DATABASE_URL"
```

`target_only` rows (present in Postgres and absent from BigQuery) are listed in
the import output and counted; they are never deleted. Review them with the
owner before deciding what to do.

## 5. Catch up and cut over

The import is idempotent: re-running it changes nothing when the source is
unchanged. When BigQuery gained rows or a row's `updated_at` moved forward, the
next run inserts or updates exactly those rows.

1. Stop the writers: the bank-sync schedule and the phai daemon/serve process.
2. Run the final catch-up import and its verification:

   ```bash
   phai admin import-bigquery --to "$PHAI_DATABASE_URL"
   ```

3. Confirm the verification is clean (`status=ok`,
   `tables_with_differences=0`, every `diffs=none`) and that the owner has
   confirmed the report.
4. Switch every install's configuration to the Postgres database URL:

   ```bash
   phai auth setup --backend postgres --actor-id <actor-id> \
     --database-url "$PHAI_DATABASE_URL"
   ```

   Remove `PHAI_DATABASE_URL` from places that should not carry it, or keep it
   in the runtime environment as the installs expect.
5. Start the writers again.

## 6. Start the one-way push to Neon

After the cutover in step 5 is confirmed, start the one-way push from the
household Postgres cluster to Neon and check that it is replicating. The push, the local dumps and the failover
procedure are in [the Neon failover runbook](neon-failover.md). Tailnet
access remains the path to the household server.

Only after step 5 is confirmed does the next layer
(`phai-postgres-only`) remove SQLite, BigQuery and this importer. Deleting the
BigQuery dataset itself remains the owner's separate decision.
