---
type: ADR
id: "0045"
title: "No audit log"
status: active
date: 2026-12-23
supersedes: "0005"
---

## Context

ADR-0005 made every write emit an `AuditEvent` into an append-only table, so that a user could replay history and see how a row got its value. In a year of use:

- No command, report, view or web screen ever read the table. It was write-only.
- It was the largest table in the database by row count and the fastest growing, because each sync logged every account and transaction it re-sent, changed or not.
- Each new write path needed a paired insert, helper functions, parameters that existed only to name the event, and tests that asserted on it.

phai is a personal tool, run by the people who own the data. There is no third party to account to.

## Decision

**phai keeps no audit log.** `AuditEvent`, `FinanceStore::insert_audit_events` and every call to it are removed, and migration 046 drops the `audit_log` table. Rows keep `actor_id`, `idempotency_key`, `created_at` and `updated_at`, which reports and deduplication do use.

The Neon push guard used the log's newest event to decide which side had the last write. It now takes the newest `updated_at`/`created_at` across every table, so a rule or a template edited on Neon still blocks the push.

## Options considered

- **Remove it** (chosen): less code on every write path and no growth.
- **Log only rows that changed**: stops most of the growth, keeps the ceremony, and still nobody reads it.
- **Keep it with a retention window**: same ceremony, and the window would delete the only thing it promised.

## Consequences

- **Easier**: a new write path is a store call and a test on the resulting state.
- **Harder**: the previous value of a row is not in the database. Recover it from the daily local dump (14 days) or from Neon's restore window ([runbook](../runbooks/neon-failover.md)).
- A row deleted on Neon during a failover, with no other write, is invisible to the push guard. The runbook already requires a failback before the push resumes.
- **Re-evaluation trigger**: a feature that reads history, such as undo. It should store what that feature needs, not a general log.
