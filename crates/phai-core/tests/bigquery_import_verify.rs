#![cfg(feature = "test-support")]

use phai_core::import::bigquery::{import_source, LATEST_SCHEMA_VERSION};
use phai_core::import::mapping::mapping_for_table;
use phai_core::import::source::{MemoryImportSource, SourceRow};
use phai_core::import::verify::{
    mask_connection_url, verify_source, verify_source_checked, VerificationReport,
};
use phai_core::storage::postgres::PostgresStore;
use phai_core::storage::FinanceStore;
use phai_core::test_support::postgres::PostgresCluster;
use std::path::PathBuf;

fn mapping_columns(table: &str) -> Vec<String> {
    mapping_for_table(table)
        .unwrap_or_else(|| panic!("missing mapping for {table}"))
        .columns
        .iter()
        .map(|column| column.source_column.to_string())
        .collect()
}

fn source_row(entries: &[(&str, Option<&str>)]) -> SourceRow {
    entries
        .iter()
        .map(|(column, value)| ((*column).to_string(), value.map(str::to_string)))
        .collect()
}

async fn postgres_schema_versions(store: &PostgresStore) -> Vec<String> {
    let schema_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../schema/postgres");
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&schema_dir)
        .unwrap_or_else(|error| panic!("read {}: {error}", schema_dir.display()))
        .map(|entry| entry.expect("schema entry").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "sql"))
        .collect();
    paths.sort();
    assert!(!paths.is_empty(), "no Postgres migrations found");
    let mut versions = Vec::new();
    for path in paths {
        let sql = std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
        store
            .apply_sql(&sql)
            .await
            .unwrap_or_else(|error| panic!("apply {}: {error}", path.display()));
        let version = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .expect("migration file name")
            .to_string();
        versions.push(version);
    }
    assert_eq!(
        versions.last().map(String::as_str),
        Some(LATEST_SCHEMA_VERSION),
        "latest Postgres migration must match the importer's required version"
    );
    versions
}

async fn record_versions(store: &PostgresStore, versions: &[String]) {
    for version in versions {
        store
            .record_migration(version)
            .await
            .unwrap_or_else(|error| panic!("record {version}: {error}"));
    }
}

async fn connect(
    cluster: &PostgresCluster,
) -> (tokio_postgres::Client, tokio::task::JoinHandle<()>) {
    let (client, connection) = tokio_postgres::connect(cluster.url(), tokio_postgres::NoTls)
        .await
        .expect("connect to throwaway Postgres cluster");
    let connection_task = tokio::spawn(async move {
        let _ = connection.await;
    });
    (client, connection_task)
}

fn account_source_row(account_id: &str) -> SourceRow {
    source_row(&[
        ("account_id", Some(account_id)),
        ("owner", Some("synthetic-owner")),
        ("account_type", Some("checking")),
        ("bank", Some("synthetic-bank")),
        ("label", Some("Synthetic verification account")),
        ("pluggy_account_id", Some("pluggy-synthetic")),
        ("pluggy_item_id", Some("item-synthetic")),
        ("status", Some("active")),
        ("actor_id", Some("actor-account")),
        ("idempotency_key", Some(account_id)),
        ("metadata_json", Some("{}")),
        ("created_at", Some("2026-01-02T03:04:05Z")),
        ("updated_at", Some("2026-01-03T04:05:06Z")),
    ])
}

fn transaction_source_row(
    transaction_id: &str,
    account_id: &str,
    transaction_date: &str,
    amount: &str,
    amount_cents: Option<&str>,
) -> SourceRow {
    let mut entries = vec![
        ("transaction_id", Some(transaction_id)),
        ("account_id", Some(account_id)),
        ("transaction_date", Some(transaction_date)),
        ("raw_description", Some("Synthetic raw description")),
        ("description", Some("Synthetic verification transaction")),
        ("amount", Some(amount)),
        ("tx_type", Some("debit")),
        ("category_source", Some("rule")),
        ("payment_status", Some("posted")),
        ("source", Some("pluggy")),
        ("actor_id", Some("actor-transaction")),
        ("idempotency_key", Some(transaction_id)),
        ("metadata_json", Some("{}")),
        ("created_at", Some("2026-02-10T12:00:00Z")),
        ("updated_at", Some("2026-02-11T13:30:00Z")),
    ];
    if let Some(cents) = amount_cents {
        entries.push(("amount_cents", Some(cents)));
    }
    source_row(&entries)
}

fn verification_source() -> MemoryImportSource {
    MemoryImportSource::new()
        .with_table(
            "accounts",
            mapping_columns("accounts"),
            vec![
                account_source_row("acct-verify-1"),
                account_source_row("acct-verify-2"),
            ],
        )
        .with_table(
            "transactions",
            mapping_columns("transactions"),
            vec![
                transaction_source_row(
                    "tx-verify-1",
                    "acct-verify-1",
                    "2026-02-10",
                    "-10.00",
                    Some("-1000"),
                ),
                transaction_source_row("tx-verify-2", "acct-verify-2", "2026-03-05", "25.50", None),
            ],
        )
}

#[tokio::test(flavor = "current_thread")]
async fn bigquery_import_verify_runs_at_end_of_import() {
    let cluster = PostgresCluster::start().expect("start throwaway Postgres cluster");
    let store = PostgresStore::new(cluster.url()).expect("create PostgresStore");
    let versions = postgres_schema_versions(&store).await;
    record_versions(&store, &versions).await;

    let source = verification_source();
    let report = import_source(&source, cluster.url())
        .await
        .expect("import with verification at the end");
    assert!(
        report.verification.is_clean(),
        "verification after import should be clean: {}",
        report.verification.render()
    );
    assert_eq!(report.verification.exit_code(), 0);
    let transactions = report
        .verification
        .table("transactions")
        .expect("transactions should be verified");
    assert_eq!(transactions.source_rows, 2);
    assert_eq!(transactions.target_rows, 2);
    assert_eq!(transactions.source_key_hash, transactions.target_key_hash);
    let money = transactions
        .money
        .as_ref()
        .expect("transactions is a money table");
    assert_eq!(money.source_count, 2);
    assert_eq!(money.target_count, 2);
    assert_eq!(money.source_cents, 1_550);
    assert_eq!(money.target_cents, 1_550);
    assert_eq!(money.source_buckets, money.target_buckets);
    assert_eq!(money.source_buckets.len(), 2);
    assert!(
        report.verification.table("accounts").is_some(),
        "all mapped tables should be verified"
    );

    // Change the target amount without moving updated_at; the rerun leaves the
    // row untouched and the end-of-import verification must surface the diff.
    let (client, connection_task) = connect(&cluster).await;
    client
        .execute(
            "UPDATE transactions SET amount = amount - 1.50 WHERE transaction_id = $1",
            &[&"tx-verify-1"],
        )
        .await
        .expect("mutate target amount");
    let rerun = import_source(&source, cluster.url())
        .await
        .expect("rerun still succeeds and reports verification differences");
    assert_eq!(rerun.rows, 0, "unchanged updated_at must not rewrite rows");
    assert!(rerun.verification.has_differences());
    assert_ne!(rerun.verification.exit_code(), 0);
    let transactions_after = rerun
        .verification
        .table("transactions")
        .expect("transactions should be verified");
    assert_eq!(transactions_after.source_rows, 2);
    assert_eq!(transactions_after.target_rows, 2);
    assert_eq!(
        transactions_after.source_key_hash,
        transactions_after.target_key_hash
    );
    assert!(
        transactions_after
            .differences
            .iter()
            .any(|difference| difference.kind() == "money_sum"),
        "amount change should be reported as a money_sum difference"
    );
    let error = rerun
        .verification
        .ensure_clean()
        .expect_err("a differing report must fail clean-check");
    let message = format!("{error:#}");
    assert!(message.contains("transactions"), "missing table: {message}");
    assert!(message.contains("money_sum"), "missing kind: {message}");

    drop(client);
    connection_task.abort();
    let _ = connection_task.await;
    drop(store);
    drop(cluster);
}

#[tokio::test(flavor = "current_thread")]
async fn bigquery_import_verify_standalone_reports_differences() {
    let cluster = PostgresCluster::start().expect("start throwaway Postgres cluster");
    let store = PostgresStore::new(cluster.url()).expect("create PostgresStore");
    let versions = postgres_schema_versions(&store).await;
    record_versions(&store, &versions).await;

    let source = verification_source();
    import_source(&source, cluster.url())
        .await
        .expect("initial import");

    let clean = verify_source(&source, cluster.url())
        .await
        .expect("standalone verification on matching sides");
    assert!(clean.is_clean(), "{}", clean.render());
    assert_eq!(clean.exit_code(), 0);
    assert_eq!(clean.target, cluster.url());

    let (client, connection_task) = connect(&cluster).await;
    client
        .execute(
            "UPDATE transactions SET amount = amount - 1.50 WHERE transaction_id = $1",
            &[&"tx-verify-1"],
        )
        .await
        .expect("mutate target amount");

    let money_diff = verify_source(&source, cluster.url())
        .await
        .expect("standalone verification reports differences");
    assert!(money_diff.has_differences());
    assert_ne!(money_diff.exit_code(), 0);
    let transactions = money_diff
        .table("transactions")
        .expect("transactions should be verified");
    assert_eq!(transactions.source_rows, transactions.target_rows);
    assert_eq!(transactions.source_key_hash, transactions.target_key_hash);
    assert!(transactions
        .differences
        .iter()
        .any(|difference| difference.kind() == "money_sum"));
    assert!(!transactions
        .differences
        .iter()
        .any(|difference| difference.kind() == "row_count"));
    let output = money_diff.render();
    assert!(output.contains("table=transactions"));
    assert!(output.contains("money_sum"));
    assert!(output.contains(&transactions.source_key_hash));
    assert!(
        !output.contains("Synthetic verification transaction"),
        "output must not expose row contents"
    );
    let checked_error = verify_source_checked(&source, cluster.url())
        .await
        .expect_err("checked standalone verification must fail on a difference");
    let checked_message = format!("{checked_error:#}");
    assert!(checked_message.contains("transactions"));
    assert!(checked_message.contains("money_sum"));

    client
        .execute(
            "DELETE FROM transactions WHERE transaction_id = $1",
            &[&"tx-verify-2"],
        )
        .await
        .expect("delete a target row");

    let row_diff = verify_source(&source, cluster.url())
        .await
        .expect("standalone verification reports row differences");
    let transactions = row_diff
        .table("transactions")
        .expect("transactions should be verified");
    assert_eq!(transactions.source_rows, 2);
    assert_eq!(transactions.target_rows, 1);
    for kind in ["row_count", "primary_key_hash", "money_count", "money_sum"] {
        assert!(
            transactions
                .differences
                .iter()
                .any(|difference| difference.kind() == kind),
            "expected a {kind} difference, got {:?}",
            transactions.differences
        );
    }
    let output = row_diff.render();
    for kind in ["row_count", "primary_key_hash", "money_count", "money_sum"] {
        assert!(
            output.contains(kind),
            "rendered output should name {kind}: {output}"
        );
    }
    assert_eq!(
        row_diff
            .tables
            .iter()
            .map(|table| table.table.as_str())
            .collect::<Vec<_>>(),
        vec!["accounts", "transactions"]
    );

    drop(client);
    connection_task.abort();
    let _ = connection_task.await;
    drop(store);
    drop(cluster);
}

#[tokio::test(flavor = "current_thread")]
async fn bigquery_import_verify_output_masks_connection_url_password() {
    let cluster = PostgresCluster::start().expect("start throwaway Postgres cluster");
    let store = PostgresStore::new(cluster.url()).expect("create PostgresStore");
    let versions = postgres_schema_versions(&store).await;
    record_versions(&store, &versions).await;

    let source = MemoryImportSource::new().with_table(
        "accounts",
        mapping_columns("accounts"),
        vec![account_source_row("acct-verify-mask")],
    );
    import_source(&source, cluster.url())
        .await
        .expect("import before masked standalone verification");
    let secret = "synthetic-secret-password";
    let password_url = cluster.url().replacen(
        "postgres://postgres@",
        &format!("postgres://postgres:{secret}@"),
        1,
    );
    let report: VerificationReport = verify_source(&source, &password_url)
        .await
        .expect("verification connects with a password-bearing URL");
    assert!(report.is_clean(), "{}", report.render());
    assert!(
        report.table("accounts").is_some(),
        "standalone verification must compare the source's mapped tables"
    );
    assert!(
        !report.target.contains(secret),
        "stored target URL must mask the password: {}",
        report.target
    );
    assert!(report.target.contains("***"));
    let output = report.render();
    assert!(
        !output.contains(secret),
        "rendered output must mask the password: {output}"
    );
    assert!(
        output.contains("postgres://postgres:***@127.0.0.1:"),
        "rendered output should show the masked URL: {output}"
    );

    let masked = mask_connection_url(
        "postgres://user:synthetic-secret@db.example/phai?sslmode=require&password=synthetic-query-secret",
    );
    assert!(!masked.contains("synthetic-secret"));
    assert!(!masked.contains("synthetic-query-secret"));
    assert!(masked.contains("postgres://user:***@db.example/phai"));
    assert!(masked.contains("password=***"));

    drop(store);
    drop(cluster);
}
