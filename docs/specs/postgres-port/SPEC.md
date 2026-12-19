---
id: phai-postgres-port
title: "Port every BigQuery table to Postgres, with an importer that proves nothing was lost"
version: 1.0.0
status: draft
date: 2026-12-19
owner: Felipe Broering
target: phai-run/phai
baseline: 974bb2cdcc3accbfeb8f7ce54ef91551874b15ee
follows: phai-postgres-store
followed_by: phai-postgres-only
---

# Port the BigQuery data to Postgres

## Intent

The first layer (`phai-postgres-store`) added a `postgres` backend next to SQLite and
BigQuery. The owner's decision for the end state is stricter than "Postgres as the target":
phai keeps **one** persistence, Postgres, with no SQLite, no BigQuery, no compatibility
layer and no rollback path. phai has a single household of users, so nothing needs to keep
working on the old backends.

The one thing that must survive the move is the data in BigQuery: a full year of the
household's finances, already categorized, with rules, budgets, forecasts, plan scenarios,
split transactions and receipt items. This layer exists to move that data without losing a
row or a cent, and to prove it.

It does two things. First, Postgres learns the features that only BigQuery has today
(transaction splits and detailing, receipt items), because their tables are part of the
data. Second, an importer copies every BigQuery table into Postgres, column by column, and a
verification compares both sides table by table. The importer refuses to run when a BigQuery
column has no destination, so a column can never be dropped in silence.

The real import is an operator step after this layer lands (see Rollout). The layer after
this one (`phai-postgres-only`) deletes SQLite, BigQuery and the importer.

## Requirements

### R1. A decision record makes Postgres the only persistence

- **statement:** a new ADR in `docs/adr/` records that phai keeps a single persistence,
  Postgres (primary on the household server, one-way push to Neon, tailnet access), and
  that SQLite and BigQuery are removed without a compatibility layer or a rollback path,
  after an importer copies and verifies the BigQuery data. It supersedes the parts of ADR
  0042 that keep three backends during a transition, and from it on a new migration lands
  only in `schema/postgres/`. `docs/adr/README.md` lists it and `AGENTS.md` states the
  single-tree migration rule.
- **proof:** command: test -f docs/adr/0043-postgres-only-persistence.md && grep -q 0043 docs/adr/README.md && grep -q "schema/postgres" AGENTS.md

### R2. Postgres holds the split, detailing and receipt tables

- **statement:** new idempotent migrations in `schema/postgres/` (numbered after `043`)
  create `transaction_splits`, `transaction_split_lines`, `split_review_policies` and
  `receipt_items` with every column the BigQuery tables have after the whole
  `schema/bigquery/` tree, mapped to Postgres types (`NUMERIC` for money, `DATE` and
  `TIMESTAMPTZ` for dates, `JSONB` for JSON, `BOOLEAN` for flags), with the primary keys and
  foreign keys the data implies. A `postgres_migrations` test checks that the four
  tables exist with those columns, and the whole tree still applies twice.
- **proof:** command: scripts/check-postgres-migrations.sh 999 && scripts/cargo-test-nonempty.sh -p phai-core --features test-support postgres_migrations

### R3. PostgresStore implements splits, detailing and receipt search

- **statement:** every `FinanceStore` method that `PostgresStore` answers today with the
  "BigQuery only" error (`split_bigquery_only_error`) has a real implementation with the
  behavior of `BigQueryStore`: applying, reading and clearing a transaction split, split
  candidates, receipt items and the receipt search. The error helper is removed. Money stays
  `rust_decimal::Decimal`, every SQL parameter is bound, and every write emits its
  `AuditEvent` as the BigQuery store does.
- **proof:** command: scripts/cargo-test-nonempty.sh -p phai-core --features test-support postgres_splits

### R4. The importer copies every table and refuses an unmapped column

- **statement:** `phai_core::import::bigquery` copies the BigQuery dataset into a Postgres
  database through an `ImportSource` seam (the BigQuery client in production, an in-memory
  source in tests). A declared mapping lists, for every BigQuery table, each column and its
  Postgres destination, or the reason it is dropped. Before writing, the importer reads the
  source's live column list and refuses to start, naming the table and column, when the
  source has a column the mapping does not cover. It copies tables in foreign-key order and
  rows in primary-key order, in batches, preserving ids, timestamps, actors and the audit
  log. Money passes as a decimal string or as integer cents, never through a float. It never
  writes to the source, and it refuses a target whose schema version is not the latest.
- **proof:** command: scripts/cargo-test-nonempty.sh -p phai-core --features test-support bigquery_import

### R5. The import is idempotent and catches up

- **statement:** running the importer again on the same source and target changes nothing.
  When the source gained rows, or a row's `updated_at` moved forward, since the last run,
  the next run inserts or updates exactly those rows, so the operator can import once, stop
  the writers, and run a final catch-up before switching installs. A row present in the
  target and absent from the source is reported, never deleted.
- **proof:** command: scripts/cargo-test-nonempty.sh -p phai-core --features test-support bigquery_import_rerun

### R6. A verification compares both sides table by table

- **statement:** a verification, run at the end of every import and on its own, compares
  source and target for every mapped table: row counts, a hash of the sorted primary keys,
  and for money tables the count and the sum of the amount (in cents) per month and per
  account. It prints one line per table and exits non-zero on any difference, naming the
  table and the kind of difference. Its output shows counts, sums and hashes only, and the
  connection URL masked.
- **proof:** command: scripts/cargo-test-nonempty.sh -p phai-core --features test-support bigquery_import_verify

### R7. An operator command and a runbook

- **statement:** `phai admin import-bigquery` runs the importer from the configured BigQuery
  dataset into the Postgres database given by `--to` or `PHAI_DATABASE_URL`, with
  `--check` (live column check only), `--dry-run` (plan and counts, no writes) and
  `--verify-only`. `docs/runbooks/bigquery-to-postgres.md` describes the rollout below step
  by step, with the commands and what a clean verification looks like.
- **proof:** command: scripts/cargo-test-nonempty.sh -p phai-cli --test import_bigquery && test -f docs/runbooks/bigquery-to-postgres.md

## Rollout (operator steps after this layer lands, outside the campaign)

1. Back up the runtime configs and keep the BigQuery dataset untouched (deleting it later is a
   separate decision of the owner).
2. Create the `phai` database and its roles on the household server's PostgreSQL 17 cluster
   and apply `admin migrate`.
3. `phai admin import-bigquery --check`, then `--dry-run`, then the import; the verification
   must show no difference. The owner reads the report and confirms.
4. Stop the writers (bank sync schedule, daemon), run the catch-up import and its
   verification, switch every install's configuration to the Postgres URL, start the writers.
5. Start the one-way push to Neon.

Only after step 4 is confirmed does the `phai-postgres-only` layer delete SQLite, BigQuery
and the importer.

## Non-goals

- Removing SQLite or BigQuery code, trees, tests or dependencies (`phai-postgres-only`).
- Connecting to BigQuery, the household server or Neon from code under test, CI or a
  campaign node. The real import is the operator's step 3.
- Changing the device invite or the web app.
- Keeping SQLite and Postgres answers identical for new features: the SQLite oracle only
  matters for the layer-one parity tests, which the next layer deletes.

## Constraints

- Privacy rules of `AGENTS.md` hold: fixtures are synthetic; no production value, name or
  account label in code, tests, docs or logs. The runbook shows the shape of a clean
  report, never real numbers.
- Money is `rust_decimal::Decimal` end to end, or integer cents; no `f64`/`f32` for amounts.
- No `#[allow(...)]`, no `--no-verify`.
- Every node leaves `cargo fmt --all -- --check`, `cargo clippy --all-targets --all-features
  -- -D warnings`, `cargo test --workspace --all-features` and `cargo deny check licenses`
  passing, `sentrux check .` clean, and no `sentrux gate .` degradation.
- Every new test's function name contains the filter its requirement's proof uses;
  `scripts/cargo-test-nonempty.sh` fails a filter that matches no test.
- The test cluster starts with `LC_ALL=C` (macOS refuses another locale).

## Risks

| Risk | Impact | Mitigation |
| --- | --- | --- |
| A BigQuery column has no Postgres destination | data silently lost | R4 refuses to start on an unmapped column |
| A row written to BigQuery during the cutover | a missing transaction | R5 catch-up after the writers stop; R6 compares the key hashes |
| Money rounded through a float | wrong totals | R4 passes decimal strings or cents; R6 compares cent sums per month and account |
| A split or receipt behavior ported with a different meaning | wrong detailing | R3 follows the BigQuery store, tested on the throwaway cluster |
| A test or node reaches a real database | production data changed | Non-goals; only the throwaway cluster and the in-memory source run in tests |
