use assert_cmd::prelude::*;
use phai_core::import::mapping::mapping_for_table;
use phai_core::migrations::run_migrations;
use phai_core::test_support::postgres::PostgresCluster;
use phai_core::{AppConfig, BackendKind, PostgresStore};
use serde_json::{json, Value};
use std::fs;
use std::path::Path;
use std::process::{Command, Output};
use tempfile::TempDir;

fn cargo_bin() -> Command {
    Command::cargo_bin("phai").expect("phai binary")
}

fn base_env<'a>(cmd: &'a mut Command, config_dir: &Path, data_dir: &Path) -> &'a mut Command {
    cmd.env("FINANCE_OS_CONFIG_DIR", config_dir)
        .env("FINANCE_OS_DATA_DIR", data_dir)
        .env("FINANCE_OS_NO_AUTO_UPDATE", "1")
        .env_remove("PHAI_DATABASE_URL")
        .env_remove("PHAI_IMPORT_SOURCE_FIXTURE")
        .env_remove("ANTHROPIC_API_KEY")
        .env_remove("ANTHROPIC_AUTH_TOKEN")
        .env_remove("OPENAI_API_KEY")
        .env_remove("DEEPSEEK_API_KEY")
        .env_remove("OLLAMA_BASE_URL")
}

fn run_cli(config_dir: &Path, data_dir: &Path, configure: impl FnOnce(&mut Command)) -> Output {
    let mut cmd = cargo_bin();
    base_env(&mut cmd, config_dir, data_dir);
    configure(&mut cmd);
    cmd.output().expect("run phai command")
}

fn table_fixture(table: &str, rows: Vec<Value>) -> Value {
    let columns: Vec<&str> = mapping_for_table(table)
        .unwrap_or_else(|| panic!("missing mapping for {table}"))
        .columns
        .iter()
        .map(|column| column.source_column)
        .collect();
    json!({
        "columns": columns,
        "rows": rows,
    })
}

fn account_row(account_id: &str) -> Value {
    json!({
        "account_id": account_id,
        "owner": "synthetic-owner",
        "account_type": "checking",
        "bank": "synthetic-bank",
        "label": "Synthetic CLI account",
        "pluggy_account_id": "pluggy-synthetic",
        "pluggy_item_id": "item-synthetic",
        "status": "active",
        "actor_id": "actor-cli",
        "idempotency_key": account_id,
        "metadata_json": "{}",
        "created_at": "2026-01-02T03:04:05Z",
        "updated_at": "2026-01-03T04:05:06Z",
    })
}

fn transaction_row(transaction_id: &str, date: &str, amount: &str) -> Value {
    json!({
        "transaction_id": transaction_id,
        "account_id": "acct-cli-1",
        "transaction_date": date,
        "raw_description": "Synthetic raw description",
        "description": "Synthetic CLI transaction",
        "amount": amount,
        "tx_type": "debit",
        "category_source": "rule",
        "payment_status": "posted",
        "source": "pluggy",
        "actor_id": "actor-cli",
        "idempotency_key": transaction_id,
        "metadata_json": "{}",
        "created_at": "2026-02-10T12:00:00Z",
        "updated_at": "2026-02-11T13:30:00Z",
    })
}

fn write_fixture(path: &Path, tables: Value) {
    let content = json!({ "tables": tables }).to_string();
    fs::write(path, content).expect("write source fixture");
}

fn full_fixture() -> Value {
    json!({
        "accounts": table_fixture("accounts", vec![account_row("acct-cli-1")]),
        "transactions": table_fixture(
            "transactions",
            vec![
                transaction_row("tx-cli-1", "2026-02-10", "-10.00"),
                transaction_row("tx-cli-2", "2026-03-05", "25.50"),
            ],
        ),
    })
}

async fn migrate_target(cluster: &PostgresCluster) {
    let store = PostgresStore::new(cluster.url()).expect("create PostgresStore");
    let config = AppConfig {
        backend: BackendKind::Postgres,
        database_url: Some(cluster.url().to_string()),
        actor_id: "test-actor".to_string(),
        ..Default::default()
    };
    let applied = run_migrations(&store, &config)
        .await
        .expect("apply Postgres migrations");
    assert!(
        !applied.is_empty(),
        "fresh target must receive the Postgres migrations"
    );
}

#[test]
fn import_bigquery_help_lists_target_and_modes() {
    let temp = TempDir::new().expect("tempdir");
    let config_dir = temp.path().join("config");
    let data_dir = temp.path().join("data");
    let output = run_cli(&config_dir, &data_dir, |cmd| {
        cmd.args(["admin", "import-bigquery", "--help"]);
    });
    assert!(
        output.status.success(),
        "help failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    for expected in [
        "--to",
        "--check",
        "--dry-run",
        "--verify-only",
        "PHAI_DATABASE_URL",
    ] {
        assert!(
            stdout.contains(expected),
            "help should mention {expected}:\n{stdout}"
        );
    }
}

#[test]
fn import_bigquery_refuses_missing_target() {
    let temp = TempDir::new().expect("tempdir");
    let config_dir = temp.path().join("config");
    let data_dir = temp.path().join("data");
    let output = run_cli(&config_dir, &data_dir, |cmd| {
        cmd.args(["admin", "import-bigquery"]);
    });
    assert!(
        !output.status.success(),
        "import without a target must fail"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("--to") && stderr.contains("PHAI_DATABASE_URL"),
        "refusal should name both target sources:\n{stderr}"
    );
}

#[test]
fn import_bigquery_refuses_conflicting_modes() {
    let temp = TempDir::new().expect("tempdir");
    let config_dir = temp.path().join("config");
    let data_dir = temp.path().join("data");
    let output = run_cli(&config_dir, &data_dir, |cmd| {
        cmd.args([
            "admin",
            "import-bigquery",
            "--to",
            "postgres://synthetic@127.0.0.1:1/phai",
            "--check",
            "--dry-run",
        ]);
    });
    assert!(
        !output.status.success(),
        "conflicting modes must be refused"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("--check")
            && stderr.contains("--dry-run")
            && stderr.contains("mutuamente exclusivos"),
        "refusal should name the conflicting flags:\n{stderr}"
    );
}

#[test]
fn import_bigquery_check_refuses_unmapped_live_column() {
    let temp = TempDir::new().expect("tempdir");
    let config_dir = temp.path().join("config");
    let data_dir = temp.path().join("data");
    let fixture = temp.path().join("source.json");
    let mut columns: Vec<String> = mapping_for_table("accounts")
        .expect("accounts mapping")
        .columns
        .iter()
        .map(|column| column.source_column.to_string())
        .collect();
    columns.push("unexpected_column".to_string());
    write_fixture(
        &fixture,
        json!({
            "accounts": {
                "columns": columns,
                "rows": [],
            }
        }),
    );

    let output = run_cli(&config_dir, &data_dir, |cmd| {
        cmd.args(["admin", "import-bigquery", "--check"])
            .env("PHAI_IMPORT_SOURCE_FIXTURE", &fixture);
    });
    assert!(
        !output.status.success(),
        "an unmapped live column must be refused"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("accounts") && stderr.contains("unexpected_column"),
        "refusal should name the table and column:\n{stderr}"
    );
}

#[test]
fn import_bigquery_dry_run_masks_database_url_password() {
    let temp = TempDir::new().expect("tempdir");
    let config_dir = temp.path().join("config");
    let data_dir = temp.path().join("data");
    let fixture = temp.path().join("source.json");
    write_fixture(&fixture, full_fixture());

    let output = run_cli(&config_dir, &data_dir, |cmd| {
        cmd.args([
            "admin",
            "import-bigquery",
            "--dry-run",
            "--to",
            "postgres://phai_app:authority-secret@db.example.invalid:5432/phai?password=query-secret",
        ])
        .env("PHAI_IMPORT_SOURCE_FIXTURE", &fixture);
    });
    assert!(
        output.status.success(),
        "dry-run failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("dry-run target="),
        "missing header:\n{stdout}"
    );
    assert!(
        stdout.contains("table=accounts rows=1") && stdout.contains("table=transactions rows=2"),
        "missing table counts:\n{stdout}"
    );
    assert!(
        stdout.contains("nenhuma escrita"),
        "dry-run should state that nothing is written:\n{stdout}"
    );
    assert!(
        !stdout.contains("authority-secret") && !stdout.contains("query-secret"),
        "dry-run must mask the target password:\n{stdout}"
    );
    assert!(
        stdout.contains("***"),
        "masked password marker missing:\n{stdout}"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn import_bigquery_full_cli_flow_uses_in_memory_source() {
    let temp = TempDir::new().expect("tempdir");
    let config_dir = temp.path().join("config");
    let data_dir = temp.path().join("data");
    let fixture = temp.path().join("source.json");
    write_fixture(&fixture, full_fixture());

    let cluster = PostgresCluster::start().expect("start throwaway Postgres cluster");
    migrate_target(&cluster).await;

    let output = run_cli(&config_dir, &data_dir, |cmd| {
        cmd.args([
            "admin",
            "import-bigquery",
            "--dry-run",
            "--to",
            cluster.url(),
        ])
        .env("PHAI_IMPORT_SOURCE_FIXTURE", &fixture);
    });
    assert!(
        output.status.success(),
        "dry-run failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let output = run_cli(&config_dir, &data_dir, |cmd| {
        cmd.args([
            "admin",
            "import-bigquery",
            "--verify-only",
            "--to",
            cluster.url(),
        ])
        .env("PHAI_IMPORT_SOURCE_FIXTURE", &fixture);
    });
    assert!(
        !output.status.success(),
        "verification before import must report differences"
    );
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        combined.contains("transactions") && combined.contains("row_count"),
        "pre-import verification should name table and difference:\n{combined}"
    );

    let output = run_cli(&config_dir, &data_dir, |cmd| {
        cmd.args(["admin", "import-bigquery"])
            .env("PHAI_DATABASE_URL", cluster.url())
            .env("PHAI_IMPORT_SOURCE_FIXTURE", &fixture);
    });
    assert!(
        output.status.success(),
        "import via PHAI_DATABASE_URL failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("imported table=accounts")
            && stdout.contains("imported table=transactions")
            && stdout.contains("inserted=1"),
        "import summary missing:\n{stdout}"
    );
    assert!(
        stdout.contains("verification target=") && stdout.contains("status=ok"),
        "import should end with a clean verification:\n{stdout}"
    );

    let output = run_cli(&config_dir, &data_dir, |cmd| {
        cmd.args(["admin", "import-bigquery", "--to", cluster.url()])
            .env("PHAI_IMPORT_SOURCE_FIXTURE", &fixture);
    });
    assert!(
        output.status.success(),
        "idempotent rerun failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("import total rows=0") && stdout.contains("unchanged=3"),
        "rerun should change nothing:\n{stdout}"
    );
    assert!(
        stdout.contains("status=ok"),
        "rerun verification should be clean:\n{stdout}"
    );

    let output = run_cli(&config_dir, &data_dir, |cmd| {
        cmd.args(["admin", "import-bigquery", "--verify-only"])
            .env("PHAI_DATABASE_URL", cluster.url())
            .env("PHAI_IMPORT_SOURCE_FIXTURE", &fixture);
    });
    assert!(
        output.status.success(),
        "standalone verification failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("table=transactions status=ok"),
        "standalone verification should report per-table lines:\n{stdout}"
    );

    let changed_fixture = temp.path().join("source-changed.json");
    write_fixture(
        &changed_fixture,
        json!({
            "accounts": table_fixture("accounts", vec![account_row("acct-cli-1")]),
            "transactions": table_fixture(
                "transactions",
                vec![transaction_row("tx-cli-1", "2026-02-10", "-10.00")],
            ),
        }),
    );
    let output = run_cli(&config_dir, &data_dir, |cmd| {
        cmd.args([
            "admin",
            "import-bigquery",
            "--verify-only",
            "--to",
            cluster.url(),
        ])
        .env("PHAI_IMPORT_SOURCE_FIXTURE", &changed_fixture);
    });
    assert!(
        !output.status.success(),
        "verification with a missing source row must fail"
    );
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        combined.contains("status=DIFF")
            && combined.contains("transactions")
            && combined.contains("row_count"),
        "changed verification should name table and difference:\n{combined}"
    );
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("table=transactions status=DIFF"),
        "verification output should show the differing table"
    );
}
