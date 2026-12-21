# Architecture

phai is a single-binary Rust CLI that turns a bank feed into a queryable, scriptable, reportable finance database. It connects to [Pluggy](https://pluggy.ai), normalizes everything into its Postgres database — the single persistence — and produces human-friendly reports (default) or structured JSON (`--raw`, consumed by AI agents and dashboards). The primary lives on the household server's PostgreSQL 17 cluster, with a one-way push to Neon for the off-site copy ([ADR-0043](adr/0043-postgres-only-persistence.md), [Neon failover runbook](runbooks/neon-failover.md)).

> See also: [ABSTRACTIONS.md](ABSTRACTIONS.md) for domain models · [VISION.md](VISION.md) for product direction · [adr/](adr/README.md) for individual decisions.

## Design Principles

### 1. The database is the source of truth

Every report, every agent answer, every UI surface derives from the storage layer. There is no parallel cache, no in-memory normalization layer, no derived state that can diverge. If a report disagrees with the database, the database wins and the report is wrong.

### 2. Single binary, zero ceremony

The CLI is one statically-linked binary distributed via `install.sh` and `cargo install`. Migrations are embedded at compile time. The binary self-updates atomically. There is no external runtime — no Redis, no dashboard server. Postgres is the single persistence: the primary database runs on the household server's PostgreSQL 17 cluster, reached over the network, and a one-way push keeps an off-site copy on Neon ([ADR-0043](adr/0043-postgres-only-persistence.md), [runbook](runbooks/neon-failover.md)).

This shapes everything else. New features that would require a long-running process, a sidecar, or a build step on the user's machine are rejected by default.

The exception is the installed `phai serve` production daemon: one official process per machine runs on port 80 and serves both the desktop shell on localhost and other devices on the LAN. High ports are reserved for development, preview and tests, and release builds use a `serve-80.lock` file in the configured data directory to hand over port-80 ownership before binding.

### 3. Decimal precision, always

All monetary amounts use `rust_decimal::Decimal` end-to-end: parsing, arithmetic, storage, serialization. No `f64`. No `f32`. No floating-point lies on amounts. Postgres stores money as exact `NUMERIC` and maps it to `Decimal`.

### 4. Every write is an event

Every mutation emits an `AuditEvent` into an append-only table. The dataset is a replayable log: you can rebuild derived state from raw events. This is what makes corrections safe — you don't lose the previous answer, you record a new one.

### 5. One persistence behind one trait

`FinanceStore` (in `crates/phai-core/src/storage/mod.rs`) is the seam between domain code and persistence, implemented only by `PostgresStore`. The CLI never branches on backend type. There is one migration tree, `schema/postgres/`, written for PostgreSQL 17 and embedded in the binary. The primary database lives on the household server, and a one-way push keeps an off-site copy on Neon; see [ADR-0043](adr/0043-postgres-only-persistence.md) and the [Neon failover runbook](runbooks/neon-failover.md).

### 6. Privacy is a code rule, not a code review check

No personal counterparty names, account labels, or institution-specific statement fingerprints in shared source. Classification logic lives in the runtime `rules` table or in private configuration. Shared migrations create generic infrastructure only. Shared fixtures use synthetic data.

This is enforced by review and reinforced in [AGENTS.md §1](../AGENTS.md#1-privacy--data-hygiene-hard-rules). It exists because phai is open source, the author runs it on real money, and a leak through a "harmless" hardcoded heuristic is irrecoverable.

### 7. Human-friendly by default, agent-friendly on demand

Every report has a human format (grouped, emoji-prefixed, phone-readable) and a `--raw` JSON format for agents. The human format is the default because the CLI is built for the author's daily WhatsApp pipeline; the JSON format is a peer, not an afterthought.

### 8. Conventional Commits + Release Please = no release ceremony

`feat:` / `fix:` / `BREAKING CHANGE:` on `main` drive automated versioning and changelog. Release Please opens a release PR; merging it cuts a GitHub Release; CI publishes binaries; the installed CLI auto-updates. There is no manual version bump, no manual changelog, no manual artifact upload.

## System Map

```mermaid
flowchart LR
    User["👤 User / Agent"]
    CLI["phai\n(binary, embedded migrations)"]
    Core["phai-core\n(domain, storage trait,\nPluggy client, rules,\nsplits, enrichment)"]
    PG[("Postgres\nsingle persistence — primary on the household server")]
    Neon[("Neon\none-way off-site copy")]
    Pluggy["🏦 Pluggy API\n(open finance aggregator)"]
    Releases["📦 GitHub Releases\n(self-update target)"]
    Sheet["📄 Planning sheet\n(Google Sheets, owned by the user)"]

    User -->|"shell + pipes"| CLI
    CLI -->|"FinanceStore trait"| Core
    Core -->|"SQL + deadpool pool (rustls TLS)"| PG
    PG -.->|"phai-neon-push\n(full dump, one transaction)"| Neon
    Core -->|"REST + HMAC"| Pluggy
    CLI -.->|"24h check, SHA-256 verify, atomic rename"| Releases
    Core <-->|"Sheets API + service-account JWT\n(month tabs ⇄ forecasts, ADR-0041)"| Sheet

    style PG fill:#e9d8fd,stroke:#6b46c1,color:#000
    style Neon fill:#d1ecf1,stroke:#17a2b8,color:#000
    style Pluggy fill:#fff3cd,stroke:#ffc107,color:#000
```

## Tech Stack

| Layer | Technology | Notes |
|-------|-----------|-------|
| Language | Rust (edition 2021, MSRV 1.90) | Workspace with two crates |
| CLI framework | `clap` 4.5 (derive) | Subcommand tree generated from structs |
| Persistence | Postgres 17 via `tokio-postgres` + `deadpool-postgres`, `tokio-postgres-rustls` | Single backend (`storage/postgres.rs`); primary on the household server, one-way push to Neon (`docs/runbooks/neon-failover.md`); rustls + `webpki-roots` for `sslmode=require` |
| Postgres test harness | `phai_core::test_support::postgres` (feature `test-support`) | Throwaway `initdb`/`pg_ctl` cluster; binaries via `PHAI_TEST_PG_BIN`, `PATH`, `pg_config --bindir` |
| Money | `rust_decimal` 1.36 with `serde` | End-to-end; never `f64` |
| HTTP | `reqwest` (rustls) | Used by Pluggy client and the planning sheet |
| Async | `tokio` (rt-multi-thread) | Storage trait is `async fn` |
| Errors | `anyhow` with `.context()` | `thiserror` only at domain boundaries if needed |
| Time | `chrono` (with `serde`) | UTC inside, local format at the edge |
| Migrations | `include_str!` SQL files | Registered in `phai-core::migrations`; only `schema/postgres/` |
| AI enrichment | `rig-core` | LLM-assisted classification suggestions |
| Search / dedupe | `nucleo` (fuzzy), `deunicode` | Description matching |
| CLI tests | `assert_cmd`, `predicates`, `tempfile`, `serial_test` | E2E run against the throwaway Postgres cluster |
| Release | `release-please` + GitHub Actions | Conventional Commits drive versions and CHANGELOG |

## Workspace Layout

```
phai/
├── crates/
│   ├── phai-core/                # Domain + storage trait (no CLI deps)
│   │   └── src/
│   │       ├── lib.rs            # Public re-exports
│   │       ├── models.rs         # AuditEvent, TransactionRecord, …
│   │       ├── config.rs         # AppConfig + ConfigPaths
│   │       ├── storage/
│   │       │   ├── mod.rs        # FinanceStore trait + open_store()
│   │       │   └── postgres.rs   # Postgres impl — the single persistence
│   │       ├── test_support/     # test-support feature: throwaway Postgres cluster
│   │       ├── migrations.rs     # Embedded migration registry
│   │       ├── pluggy.rs         # Pluggy REST client
│   │       ├── rules.rs          # Classification rule engine
│   │       ├── splits.rs         # Transaction split logic
│   │       ├── installments.rs   # Parcela chain detection
│   │       ├── idempotency.rs    # Idempotency key derivation
│   │       ├── legacy.rs         # CSV importer
│   │       └── enrichment/       # LLM + heuristics + CNPJ + fuzzy
│   └── phai-cli/                 # Binary
│       └── src/
│           ├── main.rs           # Clap subcommands + dispatch
│           ├── human_format.rs   # WhatsApp-friendly formatters
│           ├── enrich.rs         # `enrich` subcommand
│           ├── update.rs         # Self-update implementation
│           ├── update_state.rs   # 24h throttle state
│           ├── self_cmd.rs       # `self check` / `self update`
│           └── review.rs         # `review` HTML report
├── schema/
│   └── postgres/                 # Migrations (NNN_name.sql) — single tree, ADR-0043
├── integrations/
│   └── openclaw/                 # AI assistant skill + wrapper
├── docs/
│   ├── ARCHITECTURE.md           # This file
│   ├── ABSTRACTIONS.md           # Domain model details
│   ├── VISION.md                 # Product direction
│   ├── GETTING-STARTED.md        # Onboarding
│   └── adr/                      # Architecture Decision Records
├── .github/workflows/            # CI + Release Please
├── AGENTS.md                     # Agent guardrails
├── REPORTING_UX.md               # Reporting voice & disambiguation rules
└── install.sh                    # Single-binary installer
```

## Data Flow

### Sync (Pluggy → store)

```mermaid
sequenceDiagram
    participant U as User
    participant CLI as phai
    participant P as Pluggy client
    participant S as FinanceStore
    participant A as audit_events

    U->>CLI: phai sync pluggy
    CLI->>P: list_items() → for each item, fetch_transactions()
    P-->>CLI: TransactionRecord[] (decimal amounts)
    CLI->>S: existing_transaction_ids(ids)
    S-->>CLI: BTreeSet<String>
    CLI->>S: upsert_transactions(new + changed)
    CLI->>S: insert_audit_events([Sync{…}])
    Note over CLI,A: One AuditEvent per write op
    CLI-->>U: Human summary (or --json-summary)
```

Idempotency keys are derived from the Pluggy payload in `idempotency.rs`. Re-running `sync` is safe — `upsert_transactions` does not duplicate.

### Planning sheet (store ⇄ Google Sheets)

When `planning_sheet_id` is set, the end of every Pluggy sync (and `phai sheets sync`) reads the month tabs, diffs each row against the hidden `_phai` manifest the previous run wrote, applies the person's edits to the forecasts of the window in memory (series members included), flushes them with one `upsert_forecasts` and one audit event per forecast, then rewrites every month tab and the manifest from the store. `planning_sheet` (core) is pure; `google_sheets` is the HTTP seam. See ADR-0041.

### Report

```mermaid
sequenceDiagram
    participant U as User / Agent
    participant CLI as phai
    participant S as FinanceStore
    U->>CLI: report card-summary --raw
    CLI->>S: card_summary(month_ref)
    S-->>CLI: Vec<CardSummaryRow>  (decimal amounts)
    alt --raw
        CLI-->>U: JSON
    else default
        CLI->>CLI: human_format::card_summary(rows)
        CLI-->>U: Grouped, emoji-prefixed text
    end
```

Reports read from views, not raw tables. Views encode the business logic (sign normalization for credit-card transactions, internal-transfer exclusion, effective categorization with overrides, and display labels that fall back from `description` to `merchant_name` to `raw_description`). See the transaction anatomy migration in `schema/postgres/`.

Recurring human-reviewed transactions can inherit `description`, `purpose`, and trusted human category from prior same-merchant or same-raw-description history. This is direct replication with amount-tolerant donor scoring, not automatic rule creation; see [ADR-0033](adr/0033-recurring-human-review-replication.md).

#### Canonical reporting view chain (single source of truth)

All cash-flow/spend reporting — the CLI, the cashflow chart, and the web UI — reads **one** view chain. Dedup and classification live *inside* it; no report or query method re-derives them. This is the rule that stops the cash-flow numbers from regressing (see [ADR-0026](adr/0026-single-view-chain-canonical-source.md) and [ADR-0025](adr/0025-cashflow-basis-bill-explosion.md)):

```
transactions                       raw rows (Pluggy / OFX / legacy / manual)
  └─ v_transactions_effective      splits expansion + display labels
       └─ v_transactions_reportable  dedup: drops legacy-manual + ofx rows
            │                          shadowed by a Pluggy row, and Pluggy's
            │                          projected installment once its posted
            │                          bill line exists (anti-joins)
            └─ v_transactions_cashbasis  + canonical cash_month: a card purchase
                 │                         falls in the month its bill is PAID,
                 │                         from billing_closing_day/billing_due_day
                 ├─ v_cashflow            monthly income/expenses/net (cash basis)
                 └─ v_monthly_spend       per-category monthly spend
```

- **Cash basis, not accrual.** A family sees the month its money actually moves: a credit-card bill paid in May explodes into its individual purchases under May (not a lump payment, not on the original purchase dates). Requires `billing_closing_day`/`billing_due_day` on each card (`phai account set-billing-cycle`); without them a card falls back to the calendar posting month.
- **Internal categories** (`credit-card-payment`, `transfer-internal`, `same-person-transfer`) are the single exclusion list, applied in the views — so paying a card bill, or moving money between two *tracked* own accounts, never double-counts. Money arriving from an *untracked* account (e.g. a salary relay) is real income and is **not** excluded.
- `FinanceStore::cashflow_reportable` is a thin `SELECT … FROM v_cashflow`. New reporting reads the chain; new rules go into `v_transactions_reportable` or the exclusion list — never into a Rust query or the web layer.

To validate the chain against the bank, see the [data-consistency runbook](runbook-data-consistency.md).

### Self-update (atomic, SHA-256-verified)

See [ADR-0007](adr/0007-atomic-self-update.md). On macOS, the running binary atomically renames the new binary over its own path, then `execv`s with a `FINANCE_OS_UPDATED=<version>` sentinel to prevent loops. The sentinel disables the auto-check in the child process.

## Storage Boundary

The `FinanceStore` trait is the seam between domain code and persistence. It is intentionally wide (~50 methods) because:

1. The domain is finite. phai is not a generic ORM — every method maps to a well-known query.
2. Pushing logic into the trait keeps the implementation flat and auditable.
3. Reports are first-class methods (`daily_pulse`, `card_summary`, `cashflow`, …) because they bundle the business logic that distinguishes "raw amounts" from "what you should see."

### Postgres persistence

`storage/postgres.rs` holds `PostgresStore`, built on `tokio-postgres` with a `deadpool-postgres` pool, and implements every `FinanceStore` method. Money maps to `rust_decimal::Decimal` through `NUMERIC`; a URL that asks for TLS (`sslmode=require`, as Neon's does) connects through `rustls` with `webpki-roots`, while a URL without it connects in plain text. The configuration requires `database_url` (overridden by `PHAI_DATABASE_URL`); `phai auth setup --database-url <url>` writes it, and every place that shows it masks the password. Its migration tree is `schema/postgres/`, written for PostgreSQL 17 with one idempotent migration per change. See [ADR-0043](adr/0043-postgres-only-persistence.md).

The primary database runs on the household server's PostgreSQL 17 cluster. A one-way push (`ops/household/phai-neon-push`) restores a full dump over the Neon copy in one transaction, refusing when the copy holds a newer write; see [docs/runbooks/neon-failover.md](runbooks/neon-failover.md).

### Postgres test harness

`phai_core::test_support::postgres` (behind the `test-support` cargo feature) starts a private cluster for a test: `initdb` into a temporary directory, `pg_ctl start` on a free local port, a fresh database and a connection URL. It finds the binaries through `PHAI_TEST_PG_BIN`, then `PATH`, then `pg_config --bindir`, and its guard stops the cluster on drop and on panic. Tests use only that throwaway cluster, with synthetic fixtures; they never read `.env.local` and never connect to Neon or the household server.

When adding a new method:

- Add it to the trait in `storage/mod.rs`.
- Implement it in `storage/postgres.rs` in the same PR.
- If the implementation needs a new view, add a migration to `schema/postgres/` only.
- Test it on the throwaway Postgres cluster through the `test-support` feature. E2E tests in `crates/phai-cli/tests/` use the same cluster.

## CI & Release

`.github/workflows/ci.yml`:

- `cargo fmt --check`, `cargo clippy --all-targets --all-features -- -D warnings`, `cargo test --workspace --all-features` — CI installs PostgreSQL if needed, sets `PHAI_TEST_PG_BIN` to its bin directory, and runs every test on the throwaway cluster
- `cargo audit` via `rustsec/audit-check@v2`
- `cargo deny check licenses`

CI needs no cloud secret: tests never connect to Neon, the household server or any external database.

Release Please runs on `main`, parses Conventional Commits, and maintains an open release PR with the next version and CHANGELOG. The whole workspace ships as a single version (sourced from `workspace.package.version`, one root release-please package, one `vX.Y.Z` tag) — see [ADR-0020](adr/0020-single-workspace-version.md). Merging that PR triggers the release workflow which builds, uploads, and signs platform tarballs. The CLI's self-updater consumes those releases.

## Where to make changes

| Want to… | Edit |
|---|---|
| Add a CLI subcommand | `crates/phai-cli/src/main.rs` (clap derive) |
| Add a report | New `FinanceStore` method + `human_format.rs` formatter + view migration |
| Add a domain model | `crates/phai-core/src/models.rs` |
| Change a storage shape | New migration in `schema/postgres/`; update `migrations.rs` |
| Add a bank aggregator | New module beside `pluggy.rs`; do **not** generalize prematurely |
| Tune classification | `rules` table (runtime) or `enrichment/` (heuristics + LLM glue) |
| Change reporting voice | `human_format.rs` + update [REPORTING_UX.md](../REPORTING_UX.md) |
| Document a decision | New ADR in `docs/adr/` |
