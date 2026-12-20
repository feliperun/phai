---
type: ADR
id: "0042"
title: "Postgres storage backend as the single end-state database"
status: superseded  # in part by ADR-0043
date: 2026-12-19
---

## Context

phai currently stores data in BigQuery in production and in SQLite for local installs and
tests (see [ADR-0002](0002-financestore-trait-dual-backend.md)). BigQuery is slow and costly
for an app-like workload, and keeping two backends with two migration trees doubles every
schema change (see [ADR-0006](0006-mirrored-idempotent-migrations.md)).

The decision of 2026-12-14 is to end on Postgres only: the primary database lives on the
household server's existing PostgreSQL 17 cluster, every client reaches it over the tailnet,
and a one-way push keeps an off-site copy on Neon.

This layer is the first step of that move: it adds a third backend, `postgres`, next to
SQLite and BigQuery. Nothing is removed yet. Building the new backend beside the working
ones keeps the product working at every step and lets the existing behavior serve as the
oracle: the same operations must give the same answers on SQLite and on Postgres.

## Decision

**phai's end state is a single Postgres storage backend: the primary database on the
household server's PostgreSQL 17 cluster, reached over the tailnet, with a one-way push to
Neon for the off-site copy. During the transition this layer adds `PostgresStore` next to
the SQLite and BigQuery backends, and every new migration lands in `schema/postgres/` as
well as the two existing trees.**

Concretely, this decision means:

- `PostgresStore` implements the whole `FinanceStore` trait on `tokio-postgres` with a
  `deadpool-postgres` pool, matching `LocalStore` behavior. Money uses
  `rust_decimal::Decimal` through `NUMERIC`, never a float; URLs asking for TLS
  (`sslmode=require`) connect through `rustls` with `webpki-roots`.
- `schema/postgres/` holds one migration for each file in `schema/sqlite/`, with the same
  numeric prefix and meaning, written for PostgreSQL 17 and idempotent by construction.
  `migrations.rs` registers the tree and `admin migrate` applies it.
- A `test-support` cargo feature exposes `phai_core::test_support::postgres`, which starts
  a throwaway local cluster with `initdb`/`pg_ctl` (found via `PHAI_TEST_PG_BIN`, then
  `PATH`, then `pg_config --bindir`), stops it on drop or panic, and never touches the
  household server or Neon.
- `BackendKind` gains `Postgres` (serialized `postgres`), `AppConfig` gains
  `database_url: Option<String>`, and `PHAI_DATABASE_URL` overrides it.
  `phai auth setup --backend postgres --database-url <url>` writes the configuration.
  Every place that displays or logs the configured URL masks its password.
- During the transition, a new migration lands in `schema/postgres/` and in both
  `schema/sqlite/` and `schema/bigquery/` in the same commit, with the same numeric prefix
  and equivalent semantics. **This supersedes the "land in both `schema/sqlite/` and
  `schema/bigquery/`" placement rule of [ADR-0006](0006-mirrored-idempotent-migrations.md)
  for new migrations; ADR-0006's idempotency and immutable-history rules still hold.**

## Options considered

- **Add Postgres next to the existing backends, then migrate and remove them**
  (chosen): the product keeps working at every step, and SQLite/Postgres parity tests use
  the existing behavior as the oracle. The cost is a third implementation and a third
  migration tree for one layer.
- **Cut over to Postgres in one step**: fewer moving pieces in the end state, but it would
  require copying production data, deleting SQLite/BigQuery, and changing every install
  before the new backend is proven. Rejected — too much risk in a single change.
- **Stay on BigQuery or SQLite**: BigQuery is slow and costly for app-like workloads, and
  SQLite cannot serve every household client over the tailnet. Rejected — the end state is
  Postgres only.
- **Replace both backends immediately and drop the old migration trees**: removes the
  mirroring burden sooner, but breaks working installs and leaves no oracle for parity
  tests.

## Consequences

- **Easier**: one target database for the household server and off-site copy; a migration
  tree numbered and shaped like the existing ones; tests can prove parity against a
  throwaway cluster without production access.
- **Harder**: during the transition there are three migration trees to keep in semantic
  parity, and every new `FinanceStore` method needs a Postgres implementation.
- **Invariants for the codebase**:
  - New migrations land in `schema/postgres/` as well as `schema/sqlite/` and
    `schema/bigquery/`, with the same numeric prefix and equivalent semantics, until the
    follow-up spec removes the old trees.
  - Postgres migrations stay idempotent and are written for PostgreSQL 17 (`NUMERIC`,
    `DATE`/`TIMESTAMPTZ`, `JSONB`, `BOOLEAN`).
  - Tests for Postgres use only the throwaway cluster from `test_support::postgres`; they
    never read `.env.local` and never connect to Neon or the household server.
  - A configured database URL must never leak its password into command output, logs, or
    error messages.
  - The BigQuery-only features (transaction splits, receipt search) are not ported in this
    layer.
- **Re-evaluation triggers**: the follow-up `phai-postgres-only` spec copies production
  data, switches every install, and removes the SQLite and BigQuery backends and their
  migration trees.
