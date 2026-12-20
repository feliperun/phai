---
type: ADR
id: "0043"
title: "Postgres as the single persistence; SQLite and BigQuery removed"
status: active
date: 2026-12-19
---

## Context

[ADR-0042](0042-postgres-storage-backend.md) established Postgres as the end-state database
but kept `PostgresStore` beside SQLite and BigQuery during a transition, mirroring every new
migration across three trees. That transition phase is over. phai serves a single household,
so there is no requirement to keep the old backends working once the household's data has
moved.

The data that must survive the move lives in BigQuery: a year of categorized finances with
rules, budgets, forecasts, plan scenarios, split transactions and receipt items. The
`phai-postgres-port` spec adds the split and receipt tables to Postgres and provides an
importer that copies every BigQuery table column by column, refuses to start on an unmapped
column, and verifies both sides table by table. The real import is an operator step; only
after it is confirmed does this decision apply.

## Decision

**phai keeps a single persistence: Postgres. The primary database lives on the household
server's PostgreSQL 17 cluster, reached over the tailnet, with a one-way push to Neon for the
off-site copy. SQLite, BigQuery and the importer are removed with no compatibility layer and
no rollback path, and from this decision on a new migration lands only in `schema/postgres/`.**

Concretely, this decision means:

- The BigQuery data is copied into Postgres by the `phai admin import-bigquery` importer and
  the verification must show no difference before SQLite and BigQuery are deleted.
- SQLite and BigQuery stores, their migration trees (`schema/sqlite/`, `schema/bigquery/`),
  their tests, their backend-specific configuration and the importer itself are removed by
  the `phai-postgres-only` layer. No adapter, compatibility shim or dual-write path is kept.
- There is no rollback to SQLite or BigQuery after the switch. The BigQuery dataset is left
  untouched until its deletion is decided separately by the owner.
- Every new migration lands only in `schema/postgres/`, numbered monotonically after the
  last Postgres migration, idempotent, and written for PostgreSQL 17 (`NUMERIC` for money,
  `DATE`/`TIMESTAMPTZ` for dates, `JSONB` for JSON, `BOOLEAN` for flags). This ends the
  three-tree placement rule of ADR-0042 and [ADR-0006](0006-mirrored-idempotent-migrations.md);
  ADR-0006's idempotency and immutable-history rules still hold.
- The parts of ADR-0042 that keep three backends and three migration trees during a
  transition are superseded by this ADR; its end-state decision (Postgres primary on the
  household server with a one-way push to Neon) stays in force.
- Postgres tests use only the throwaway cluster from `test_support::postgres` and never
  connect to the household server or Neon; a configured database URL never leaks its
  password.

## Options considered

- **Postgres only, with a one-way import and verification before deletion** (chosen): one
  storage implementation, one migration tree and one schema to reason about; the operator
  proves the BigQuery data arrived before anything is removed.
- **Keep SQLite and Postgres side by side indefinitely**: preserves local-only installs and
  an oracle, but keeps two backends and two migration trees, doubling every schema change
  and contradicting the single-household premise. Rejected.
- **Keep BigQuery as a read-only archive**: avoids copying some tables, but leaves a
  production dependency, credentials and a second query dialect in the codebase. Rejected —
  the importer and verification exist to make deletion safe.
- **Keep a compatibility layer or rollback path to the old backends**: lowers the perceived
  risk of the cutover, but keeps dead code and a second persistence alive for an audience of
  one household. Rejected — the rollback is the BigQuery dataset left untouched.

## Consequences

- **Easier**: one storage backend, one migration tree, one set of schema tests; no mirrored
  migrations or SQLite/BigQuery parity oracle to maintain; a new feature touches only
  `schema/postgres/` and `PostgresStore`.
- **Harder**: no local SQLite installs remain, so development and tests require the
  throwaway Postgres cluster; a mistake in the cutover has no automated rollback and relies
  on the preserved BigQuery dataset and the pre-cutover verification.
- **Invariants for the codebase**:
  - A new migration lands only in `schema/postgres/`; adding a migration to another tree is
    a defect.
  - Every `FinanceStore` method is implemented by `PostgresStore`; there is no
    "BigQuery only" fallback.
  - BigQuery credentials, dataset configuration and SQLite file handling are removed from
    the runtime, CLI and docs once the `phai-postgres-only` layer lands.
  - Privacy rules still hold: the preserved BigQuery data is production data and never
    appears in code, tests, docs or logs.
- **Re-evaluation triggers**: a requirement for offline or local-only installs, a second
  household, or a change of the primary database or off-site copy.
