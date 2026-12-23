# Contributing to phai

Thank you for your interest in contributing!

## Prerequisites

- Rust 1.90+ (`rustup update stable`)
- PostgreSQL 17 binaries (tests start a throwaway cluster; set `PHAI_TEST_PG_BIN` to their directory)

## Getting Started

```bash
git clone https://github.com/phai-run/phai.git
cd phai
cargo build
cargo test --workspace
```

## Development Workflow

1. Fork and create a feature branch from `main`
2. Make your changes
3. Ensure all checks pass:
   ```bash
   cargo fmt --all -- --check
   cargo clippy --all-targets --all-features
   cargo test --workspace
   ```
4. Open a pull request against `main`

## Commit Messages

Use Conventional Commits so Release Please can infer the next version and changelog:

- `feat:` for new functionality
- `fix:` for bug fixes
- `docs:`, `test:`, `chore:`, and `refactor:` for supporting changes
- Add `!` after the type or a `BREAKING CHANGE:` footer for breaking changes

## Code Conventions

- Use `anyhow::Result` with `.context()` for error propagation — no `.unwrap()` in production code
- All monetary amounts use `rust_decimal::Decimal` — never `f64`
- SQL parameters must be bound, never interpolated (except table identifiers validated against an allowlist)
- New migrations must be idempotent (safe to re-run)

## Testing

End-to-end tests start a throwaway Postgres cluster in a temporary directory:

```bash
cargo test --package phai-cli
```

## Reporting Issues

Please include:
- Your Rust version (`rustc --version`)
- Your PostgreSQL version
- Steps to reproduce
