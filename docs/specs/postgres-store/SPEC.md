---
id: phai-postgres-store
title: "Postgres storage backend, proven against an ephemeral cluster"
version: 1.0.0
status: draft
date: 2026-12-19
owner: Felipe Broering
target: phai-run/phai
baseline: 47bfbe18eb3610696cafca71214b1551cc644e9b
followed_by: phai-postgres-only
---

# Postgres storage backend

## Intent

phai keeps its data in BigQuery in production and in SQLite for local installs and tests.
BigQuery is slow and costly for an app-like workload, and two backends with two migration
trees double every schema change. The decision of 2026-12-14 is to end on Postgres only:
the primary database lives on the household server's existing PostgreSQL 17 cluster, every
client reaches it over the tailnet, and a one-way push keeps an off-site copy on Neon.

This spec is the first layer of that move: a third backend, `postgres`, that implements the
whole `FinanceStore` trait, with its own migration tree and a test harness that starts a
throwaway Postgres cluster. Nothing is removed yet. The layer after this one
(`phai-postgres-only`) copies the production data, switches every install and deletes the
SQLite and BigQuery backends. Building the new backend next to the working ones keeps the
product working at every step and lets the existing behavior serve as the oracle: the same
operations must give the same answers on SQLite and on Postgres.

The Postgres driver dependencies are already declared in `crates/phai-core/Cargo.toml`
(`tokio-postgres`, `deadpool-postgres`, `tokio-postgres-rustls`, `rustls` with `ring`,
`webpki-roots`, and `rust_decimal` with `db-tokio-postgres`).

## Requirements

### R1. A decision record makes Postgres the storage target

- **statement:** a new ADR in `docs/adr/` records that phai's end state is a single Postgres
  backend (primary on the household server, one-way push to Neon, tailnet access), that this
  layer adds the backend next to SQLite and BigQuery, and that during the transition a new
  migration lands in `schema/postgres/` as well as the two existing trees. It supersedes the
  "land in both `schema/sqlite/` and `schema/bigquery/`" rule for new migrations, and
  `docs/adr/README.md` lists it. `AGENTS.md` names `schema/postgres/` in its migration
  rules.
- **proof:** command: test -f docs/adr/0042-postgres-storage-backend.md && grep -q 0042 docs/adr/README.md && grep -q "schema/postgres" AGENTS.md

### R2. Configuration selects the Postgres backend without leaking the password

- **statement:** `BackendKind` gains `Postgres` (serialized `postgres`), `AppConfig` gains
  `database_url: Option<String>`, and the environment variable `PHAI_DATABASE_URL` overrides
  it. `phai auth setup --backend postgres --database-url <url>` writes that configuration,
  and `open_store` opens a `PostgresStore` for it. A configured URL never appears in command
  output, logs or error messages with its password: every place that shows it masks the
  password.
- **proof:** command: scripts/cargo-test-nonempty.sh -p phai-core --features test-support postgres_config

### R3. A Postgres migration tree with the same numbering

- **statement:** `schema/postgres/` holds one migration for each file in `schema/sqlite/`,
  with the same numeric prefix and the same meaning (tables, indexes, views), written for
  Postgres 17 (`NUMERIC` for money, `DATE`/`TIMESTAMPTZ` for dates, `JSONB` for JSON,
  `BOOLEAN` for flags). Every file is idempotent. `migrations.rs` registers the tree for
  `BackendKind::Postgres`, and `admin migrate` applies it. Applying the whole tree twice on
  an empty database succeeds, the second pass changes nothing, and every view answers a
  `SELECT`.
- **proof:** command: scripts/check-postgres-migrations.sh 043 && scripts/cargo-test-nonempty.sh -p phai-core --features test-support postgres_migrations

### R4. PostgresStore implements every FinanceStore method

- **statement:** `crates/phai-core/src/storage/postgres.rs` holds `PostgresStore`, built on
  `tokio-postgres` with a `deadpool-postgres` pool, and it implements every method of
  `FinanceStore` with the behavior of `LocalStore`. Every SQL parameter is bound; the only
  interpolated identifiers are tables validated by `validate_table_name`. Money maps to
  `rust_decimal::Decimal` through `NUMERIC`, never a float. A URL that asks for TLS
  (`sslmode=require`, as Neon's does) connects through `rustls` with the `webpki-roots`
  trust store; a URL without it connects in plain text. No method returns a "not supported"
  error that `LocalStore` does not return.
- **proof:** command: scripts/cargo-test-nonempty.sh -p phai-core --features test-support postgres_store

### R5. A throwaway Postgres cluster for tests

- **statement:** a test harness, `phai_core::test_support::postgres` behind a `test-support`
  cargo feature, starts a private cluster for a test: `initdb` into a temporary directory,
  `pg_ctl start` on a free local port, a fresh database, and a connection URL. It finds the
  binaries through `PHAI_TEST_PG_BIN`, then `PATH`, then `pg_config --bindir`, and fails
  with a message naming those three places when none has `initdb`. The cluster stops when
  its guard is dropped, also when the test panics, so no `postgres` process outlives the
  test run. Tests never read `.env.local` and never connect to Neon or to the household
  server.
- **proof:** command: scripts/cargo-test-nonempty.sh -p phai-core --features test-support postgres_harness

### R6. The store behaviors are proven on both backends

- **statement:** every behavior the `LocalStore` unit tests cover (transactions upsert and
  dedup, snapshots, rules, categories, forecasts, plan scenarios, migrations bookkeeping)
  runs with the same assertions against `PostgresStore` on the throwaway cluster, through
  one shared test body per behavior instead of a copy per backend.
- **proof:** command: scripts/cargo-test-nonempty.sh -p phai-core --features test-support store_parity

### R7. The main CLI flows give the same answers on Postgres and on SQLite

- **statement:** `crates/phai-cli/tests/e2e_postgres.rs` runs the main flows against the
  throwaway cluster: `auth setup --backend postgres`, `admin migrate`, the synthetic Pluggy
  fixture sync the existing e2e suite uses, manual transaction upserts, rules, budget,
  forecasts and plan scenarios. For each read command it checks (`report` with `--json` or
  `--raw`, `tx` listings, `forecast` and `scenario` listings), the output on Postgres equals
  the output of the same sequence on SQLite after removing generated ids and timestamps.
- **proof:** command: scripts/cargo-test-nonempty.sh -p phai-cli --test e2e_postgres

### R8. CI runs the Postgres tests

- **statement:** the test job in `.github/workflows/ci.yml` makes Postgres binaries
  available to the harness (the runner's own PostgreSQL install through `PHAI_TEST_PG_BIN`,
  or a package install) and runs the workspace tests with the `test-support` feature, so the
  Postgres tests run on every pull request instead of being skipped.
- **proof:** command: grep -q PHAI_TEST_PG_BIN .github/workflows/ci.yml && grep -q test-support .github/workflows/ci.yml

### R9. The architecture docs and the README describe the backend

- **statement:** `docs/ARCHITECTURE.md` and `docs/ABSTRACTIONS.md` describe the Postgres
  backend, its migration tree and the test harness, and `README.md` documents
  `auth setup --backend postgres --database-url` and `PHAI_DATABASE_URL`.
- **proof:** command: grep -qi postgres docs/ARCHITECTURE.md && grep -qi postgres docs/ABSTRACTIONS.md && grep -q -- "--database-url" README.md

## Non-goals

- Removing the SQLite or BigQuery backends, their migration trees or their tests (next
  spec, `phai-postgres-only`).
- Copying production data out of BigQuery, creating the `phai` database on the household
  server, the push to Neon, or any connection to either from code or tests.
- Porting the BigQuery-only features (transaction splits and detailing, receipt search).
- Changing the device invite, which still carries a BigQuery service account.
- Changing the web app or the `phai serve` bridge beyond what `open_store` already routes.

## Constraints

- Privacy rules of `AGENTS.md` hold: no personal names, account labels or production
  values in code, migrations, fixtures or tests. Fixtures stay synthetic.
- Money is `rust_decimal::Decimal` end to end; no `f64`/`f32` for amounts.
- No `#[allow(...)]` to silence clippy, no `--no-verify`.
- Every node leaves `cargo fmt --all -- --check`, `cargo clippy --all-targets --all-features
  -- -D warnings`, `cargo test --workspace --features phai-core/test-support` and
  `cargo deny check licenses` passing, and `sentrux check .` clean with no `sentrux gate .`
  degradation on touched files.
- Existing SQLite and BigQuery behavior does not change; the existing e2e suite passes
  untouched.
- Every new test's function name contains the filter its requirement's proof uses
  (`postgres_store`, `postgres_migrations`, ...): `scripts/cargo-test-nonempty.sh` fails a
  filter that matches no test.
- Postgres refuses to start on macOS with an unset or invalid locale ("postmaster became
  multithreaded during startup"): the harness starts it with `LC_ALL=C`, as
  `scripts/check-postgres-migrations.sh` does.

## Risks

| Risk | Impact | Mitigation |
| --- | --- | --- |
| SQLite-specific SQL (date functions, `INSERT OR REPLACE`, JSON functions) ported with a different meaning | wrong numbers in reports | R6 and R7 compare both backends on the same data |
| A test cluster left running | ports and processes leak on the machine | the guard stops it on drop and on panic (R5) |
| A new dependency's license is refused | CI fails on `cargo deny` | `cargo deny check licenses` runs on every node |
| The household server or Neon is touched by a test | production data changed | tests only use the throwaway cluster; R5 forbids other URLs |
