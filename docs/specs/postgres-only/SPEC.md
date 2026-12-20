---
id: phai-postgres-only
title: "Postgres as the only persistence: delete SQLite, BigQuery and the importer"
version: 1.0.0
status: draft
date: 2026-12-19
owner: Felipe Broering
target: phai-run/phai
baseline: 974bb2cdcc3accbfeb8f7ce54ef91551874b15ee
follows: phai-postgres-port
---

# Postgres as the only persistence

## Intent

After `phai-postgres-port`, every BigQuery table lives in Postgres and the import was
verified with no difference (its rollout step 4). This layer removes everything that only
existed to keep the old backends alive: the SQLite store and its tree, the BigQuery store,
its tree and its credentials, the importer, the parity tests against SQLite, and the places
where `PostgresStore` imitates SQLite's quirks. There is no compatibility layer, no flag to
go back and no migration path for other installs: phai has one household of users, and all
of them move to the same Postgres.

What remains is one backend, one migration tree, one test harness, a device invite that
carries Postgres access, and a one-way push of the primary to Neon.

**Precondition:** the owner confirmed step 4 of the `phai-postgres-port` rollout (the import
verified clean and every install switched). This campaign is not planned before that.

## Requirements

### R1. SQLite is gone

- **statement:** `crates/phai-core/src/storage/local.rs`, `schema/sqlite/`, the `rusqlite`
  dependency, `local_db_path` and every SQLite branch in `migrations.rs` and `open_store`
  are deleted. The shared test bodies of `store_parity.rs` keep running against
  `PostgresStore` only, and the SQLite half of `e2e_postgres.rs` is gone.
  `crates/phai-cli/tests/e2e.rs` runs its flows on the throwaway cluster.
- **proof:** command: test ! -d schema/sqlite && ! grep -rq rusqlite Cargo.toml crates && scripts/cargo-test-nonempty.sh -p phai-cli --test e2e

### R2. BigQuery and the importer are gone

- **statement:** `crates/phai-core/src/storage/bigquery.rs`, `schema/bigquery/`,
  `phai_core::import::bigquery`, `phai admin import-bigquery` and its runbook, `dataset_id`
  and the BigQuery use of the service account are deleted. `BackendKind` disappears: the
  configuration needs a `database_url` (or `PHAI_DATABASE_URL`), and a command run without
  one says how to set it. The planning sheet keeps its own Google credential, which is not a
  storage credential.
- **proof:** command: test ! -d schema/bigquery && ! grep -rqi bigquery crates/phai-core/src crates/phai-cli/src && scripts/cargo-test-nonempty.sh -p phai-core --features test-support postgres_config

### R3. PostgresStore stops imitating SQLite

- **statement:** `sqlite_real_decimal` and the orderings that copy SQLite's
  second-truncated `datetime()` give way to plain Postgres semantics: money is the exact
  `NUMERIC`, and listings ordered by creation are newest first by the full timestamp, then
  by id. The tests assert those semantics directly instead of an output captured from
  SQLite.
- **proof:** command: ! grep -q "sqlite_real_decimal\|date_trunc('second'" crates/phai-core/src/storage/postgres.rs && scripts/cargo-test-nonempty.sh -p phai-core --features test-support postgres_store

### R4. The device invite carries Postgres access

- **statement:** an invite holds a Postgres URL for a member role and the actor id, sealed
  as today (Argon2id and XChaCha20-Poly1305 with a passphrase), instead of a BigQuery service
  account. The member role can read and write the application tables and cannot change the
  schema or manage roles; a migration or an operator script creates it. `phai invite create
  --database-url` masks the password in every output, and activation in `phai serve` swaps
  the store to Postgres without a restart, as it does today.
- **proof:** command: scripts/cargo-test-nonempty.sh -p phai-core --features test-support invite_postgres

### R5. A one-way push keeps an off-site copy on Neon

- **statement:** `ops/neon-push/` holds a script and the systemd service and timer units
  that dump the primary and restore it over the copy, one way only. The script takes both
  URLs from the environment of the unit, never from `.env.local`, and refuses to run when
  source and destination are the same database. A test pushes between two throwaway
  clusters and checks that the copy equals the source, and that a second push replaces it.
- **proof:** command: scripts/cargo-test-nonempty.sh -p phai-core --features test-support neon_push

### R6. Docs and CI describe one persistence

- **statement:** `docs/ARCHITECTURE.md`, `docs/ABSTRACTIONS.md`, `README.md` and
  `AGENTS.md` describe Postgres as the only persistence, the throwaway cluster for tests and
  the push to Neon; none of them presents SQLite or BigQuery as current. CI needs no GCP
  secret and runs every test on the throwaway cluster.
- **proof:** command: ! grep -qi "bigquery" README.md && grep -qi "neon" docs/ARCHITECTURE.md && grep -q PHAI_TEST_PG_BIN .github/workflows/ci.yml

## Non-goals

- Deleting the BigQuery dataset or the GCP project: a later decision of the owner.
- Installing the push timer on the household server or switching installs: operator steps.
- Changing reports, the web app or the CLI behavior beyond what the removal requires.

## Constraints

- Privacy rules of `AGENTS.md` hold: fixtures are synthetic, no production values anywhere.
- Money is `rust_decimal::Decimal` end to end; no `f64`/`f32` for amounts.
- No `#[allow(...)]`, no `--no-verify`.
- Every node leaves `cargo fmt --all -- --check`, `cargo clippy --all-targets --all-features
  -- -D warnings`, `cargo test --workspace --all-features` and `cargo deny check licenses`
  passing, `sentrux check .` clean, and no `sentrux gate .` degradation.
- Every new test's function name contains the filter its requirement's proof uses.
- Tests never connect to the household server, Neon or BigQuery.

## Risks

| Risk | Impact | Mitigation |
| --- | --- | --- |
| A behavior only the SQLite tests covered disappears with them | a regression goes unseen | R1 keeps the shared test bodies running on Postgres |
| An install still on BigQuery after this lands | that install stops working | the precondition: every install switched before planning |
| The push overwrites the primary | data loss | R5 refuses equal source and destination; the push is one way |
| The invite role can alter the schema | a member breaks the database | R4 grants no DDL and no role management |
