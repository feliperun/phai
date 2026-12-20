#![cfg(feature = "test-support")]

use chrono::{DateTime, TimeZone, Utc};
use phai_core::import::bigquery::{import_source, LATEST_SCHEMA_VERSION};
use phai_core::import::mapping::mapping_for_table;
use phai_core::import::source::{MemoryImportSource, SourceRow};
use phai_core::storage::postgres::PostgresStore;
use phai_core::storage::FinanceStore;
use phai_core::test_support::postgres::PostgresCluster;
use std::collections::BTreeMap;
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

fn account_source_row(account_id: &str, label: &str, updated_at: &str) -> SourceRow {
    source_row(&[
        ("account_id", Some(account_id)),
        ("owner", Some("synthetic-owner")),
        ("account_type", Some("checking")),
        ("bank", Some("synthetic-bank")),
        ("label", Some(label)),
        ("pluggy_account_id", Some("pluggy-synthetic")),
        ("pluggy_item_id", Some("item-synthetic")),
        ("status", Some("active")),
        ("actor_id", Some("actor-account")),
        ("idempotency_key", Some(account_id)),
        ("metadata_json", Some("{}")),
        ("created_at", Some("2026-01-02T03:04:05Z")),
        ("updated_at", Some(updated_at)),
    ])
}

fn transaction_source_row(
    transaction_id: &str,
    amount: &str,
    actor_id: &str,
    updated_at: &str,
) -> SourceRow {
    source_row(&[
        ("transaction_id", Some(transaction_id)),
        ("account_id", Some("acct-1")),
        ("transaction_date", Some("2026-02-10")),
        ("raw_description", Some("Synthetic raw description")),
        ("description", Some("Synthetic description")),
        ("amount", Some(amount)),
        ("tx_type", Some("debit")),
        ("category_source", Some("rule")),
        ("payment_status", Some("posted")),
        ("source", Some("pluggy")),
        ("actor_id", Some(actor_id)),
        ("idempotency_key", Some(transaction_id)),
        ("metadata_json", Some("{\"origin\":\"synthetic\"}")),
        ("created_at", Some("2026-02-10T12:00:00Z")),
        ("updated_at", Some(updated_at)),
    ])
}

fn audit_source_row(event_id: &str) -> SourceRow {
    source_row(&[
        ("event_id", Some(event_id)),
        ("entity_type", Some("transaction")),
        ("entity_id", Some("tx-rerun-1")),
        ("action", Some("update")),
        ("actor_id", Some("actor-audit")),
        ("event_timestamp", Some("2026-02-12T14:45:00Z")),
        ("idempotency_key", Some(event_id)),
        ("diff_json", Some("{\"amount\":\"-20.00\"}")),
    ])
}

async fn account_xmins(client: &tokio_postgres::Client) -> BTreeMap<String, String> {
    client
        .query("SELECT account_id, xmin::text FROM accounts", &[])
        .await
        .expect("read account row versions")
        .into_iter()
        .map(|row| (row.get(0), row.get(1)))
        .collect()
}

#[tokio::test(flavor = "current_thread")]
async fn bigquery_import_rerun_same_source_changes_nothing() {
    let cluster = PostgresCluster::start().expect("start throwaway Postgres cluster");
    let store = PostgresStore::new(cluster.url()).expect("create PostgresStore");
    let versions = postgres_schema_versions(&store).await;
    record_versions(&store, &versions).await;

    let source = MemoryImportSource::new().with_table(
        "accounts",
        mapping_columns("accounts"),
        vec![
            account_source_row(
                "acct-rerun-1",
                "Synthetic account 1",
                "2026-01-03T04:05:06Z",
            ),
            account_source_row(
                "acct-rerun-2",
                "Synthetic account 2",
                "2026-01-03T04:05:06Z",
            ),
        ],
    );

    let first = import_source(&source, cluster.url())
        .await
        .expect("first import");
    assert_eq!(first.rows, 2);
    assert_eq!(first.target_only, 0);
    let accounts_first = first
        .tables
        .iter()
        .find(|table| table.table == "accounts")
        .expect("accounts report");
    assert_eq!(accounts_first.inserted, 2);
    assert_eq!(accounts_first.updated, 0);
    assert_eq!(accounts_first.unchanged, 0);
    assert!(accounts_first.target_only.is_empty());

    let (client, connection_task) = connect(&cluster).await;
    let xmins_before = account_xmins(&client).await;

    let second = import_source(&source, cluster.url())
        .await
        .expect("idempotent rerun");
    assert_eq!(second.rows, 0, "rerun must not write unchanged rows");
    assert_eq!(second.batches, 0, "rerun must not open write batches");
    assert_eq!(second.target_only, 0);
    let accounts_second = second
        .tables
        .iter()
        .find(|table| table.table == "accounts")
        .expect("accounts report");
    assert_eq!(accounts_second.rows, 0);
    assert_eq!(accounts_second.batches, 0);
    assert_eq!(accounts_second.inserted, 0);
    assert_eq!(accounts_second.updated, 0);
    assert_eq!(accounts_second.unchanged, 2);
    assert!(accounts_second.target_only.is_empty());

    let xmins_after = account_xmins(&client).await;
    assert_eq!(
        xmins_before, xmins_after,
        "rerun must leave every unchanged target row untouched"
    );

    drop(client);
    connection_task.abort();
    let _ = connection_task.await;
    drop(store);
    drop(cluster);
}

#[tokio::test(flavor = "current_thread")]
async fn bigquery_import_rerun_catches_up_new_and_moved_rows() {
    let cluster = PostgresCluster::start().expect("start throwaway Postgres cluster");
    let store = PostgresStore::new(cluster.url()).expect("create PostgresStore");
    let versions = postgres_schema_versions(&store).await;
    record_versions(&store, &versions).await;

    let initial_source = MemoryImportSource::new()
        .with_table(
            "accounts",
            mapping_columns("accounts"),
            vec![account_source_row(
                "acct-1",
                "Synthetic original label",
                "2026-01-03T04:05:06Z",
            )],
        )
        .with_table(
            "transactions",
            mapping_columns("transactions"),
            vec![transaction_source_row(
                "tx-rerun-1",
                "-10.00",
                "actor-old",
                "2026-02-11T13:30:00Z",
            )],
        );
    let first = import_source(&initial_source, cluster.url())
        .await
        .expect("initial import");
    assert_eq!(first.rows, 2);
    let transactions_first = first
        .tables
        .iter()
        .find(|table| table.table == "transactions")
        .expect("transactions report");
    assert_eq!(transactions_first.inserted, 1);
    assert_eq!(transactions_first.updated, 0);

    let (client, connection_task) = connect(&cluster).await;
    let account_xmin_before = account_xmins(&client).await;

    let catch_up_source = MemoryImportSource::new()
        .with_table(
            "accounts",
            mapping_columns("accounts"),
            vec![account_source_row(
                "acct-1",
                "Synthetic changed label",
                "2026-01-03T04:05:06Z",
            )],
        )
        .with_table(
            "transactions",
            mapping_columns("transactions"),
            vec![
                transaction_source_row("tx-rerun-1", "-20.00", "actor-new", "2026-02-12T13:30:00Z"),
                transaction_source_row("tx-rerun-2", "-5.50", "actor-new", "2026-02-12T14:00:00Z"),
            ],
        );

    let catch_up = import_source(&catch_up_source, cluster.url())
        .await
        .expect("catch-up import");
    assert_eq!(catch_up.rows, 2, "only the new and moved rows are written");
    assert_eq!(catch_up.batches, 1);
    assert_eq!(catch_up.target_only, 0);

    let accounts_report = catch_up
        .tables
        .iter()
        .find(|table| table.table == "accounts")
        .expect("accounts report");
    assert_eq!(accounts_report.rows, 0);
    assert_eq!(accounts_report.inserted, 0);
    assert_eq!(accounts_report.updated, 0);
    assert_eq!(accounts_report.unchanged, 1);

    let transactions_report = catch_up
        .tables
        .iter()
        .find(|table| table.table == "transactions")
        .expect("transactions report");
    assert_eq!(transactions_report.rows, 2);
    assert_eq!(transactions_report.inserted, 1);
    assert_eq!(transactions_report.updated, 1);
    assert_eq!(transactions_report.unchanged, 0);
    assert_eq!(transactions_report.batches, 1);
    assert!(transactions_report.target_only.is_empty());

    let account_xmin_after = account_xmins(&client).await;
    assert_eq!(
        account_xmin_before, account_xmin_after,
        "a row whose updated_at did not move forward must not be rewritten"
    );
    let stored_label: String = client
        .query_one(
            "SELECT label FROM accounts WHERE account_id = $1",
            &[&"acct-1"],
        )
        .await
        .expect("read account label")
        .get(0);
    assert_eq!(
        stored_label, "Synthetic original label",
        "unchanged updated_at must not trigger an update"
    );

    let moved = client
        .query_one(
            "SELECT amount::text, actor_id, updated_at FROM transactions WHERE transaction_id = $1",
            &[&"tx-rerun-1"],
        )
        .await
        .expect("read moved transaction");
    let moved_amount: String = moved.get(0);
    let moved_actor: String = moved.get(1);
    let moved_updated: DateTime<Utc> = moved.get(2);
    assert_eq!(moved_amount, "-20.00");
    assert_eq!(moved_actor, "actor-new");
    assert_eq!(
        moved_updated,
        Utc.with_ymd_and_hms(2026, 2, 12, 13, 30, 0)
            .single()
            .expect("valid timestamp")
    );

    let added = client
        .query_one(
            "SELECT amount::text, actor_id FROM transactions WHERE transaction_id = $1",
            &[&"tx-rerun-2"],
        )
        .await
        .expect("read newly added transaction");
    let added_amount: String = added.get(0);
    let added_actor: String = added.get(1);
    assert_eq!(added_amount, "-5.50");
    assert_eq!(added_actor, "actor-new");

    drop(client);
    connection_task.abort();
    let _ = connection_task.await;
    drop(store);
    drop(cluster);
}

#[tokio::test(flavor = "current_thread")]
async fn bigquery_import_rerun_reports_target_only_without_deleting() {
    let cluster = PostgresCluster::start().expect("start throwaway Postgres cluster");
    let store = PostgresStore::new(cluster.url()).expect("create PostgresStore");
    let versions = postgres_schema_versions(&store).await;
    record_versions(&store, &versions).await;

    let initial_source = MemoryImportSource::new()
        .with_table(
            "accounts",
            mapping_columns("accounts"),
            vec![
                account_source_row("acct-1", "Synthetic account 1", "2026-01-03T04:05:06Z"),
                account_source_row("acct-2", "Synthetic account 2", "2026-01-03T04:05:06Z"),
            ],
        )
        .with_table(
            "audit_log",
            mapping_columns("audit_log"),
            vec![
                audit_source_row("evt-rerun-1"),
                audit_source_row("evt-rerun-2"),
            ],
        );
    let first = import_source(&initial_source, cluster.url())
        .await
        .expect("initial import");
    assert_eq!(first.rows, 4);

    let shrunk_source = MemoryImportSource::new()
        .with_table(
            "accounts",
            mapping_columns("accounts"),
            vec![account_source_row(
                "acct-1",
                "Synthetic account 1",
                "2026-01-03T04:05:06Z",
            )],
        )
        .with_table(
            "audit_log",
            mapping_columns("audit_log"),
            vec![audit_source_row("evt-rerun-1")],
        );

    let catch_up = import_source(&shrunk_source, cluster.url())
        .await
        .expect("catch-up with target-only rows");
    assert_eq!(catch_up.rows, 0);
    assert_eq!(catch_up.batches, 0);
    assert_eq!(catch_up.target_only, 2);

    let accounts_report = catch_up
        .tables
        .iter()
        .find(|table| table.table == "accounts")
        .expect("accounts report");
    assert_eq!(accounts_report.unchanged, 1);
    assert_eq!(accounts_report.target_only, vec!["acct-2".to_string()]);

    let audit_report = catch_up
        .tables
        .iter()
        .find(|table| table.table == "audit_log")
        .expect("audit_log report");
    assert_eq!(audit_report.unchanged, 1);
    assert_eq!(audit_report.target_only, vec!["evt-rerun-2".to_string()]);

    let (client, connection_task) = connect(&cluster).await;
    let account_count: i64 = client
        .query_one(
            "SELECT COUNT(*) FROM accounts WHERE account_id IN ('acct-1', 'acct-2')",
            &[],
        )
        .await
        .expect("count accounts")
        .get(0);
    assert_eq!(account_count, 2, "target-only account must not be deleted");
    let audit_count: i64 = client
        .query_one(
            "SELECT COUNT(*) FROM audit_log WHERE event_id IN ('evt-rerun-1', 'evt-rerun-2')",
            &[],
        )
        .await
        .expect("count audit rows")
        .get(0);
    assert_eq!(audit_count, 2, "target-only audit row must not be deleted");

    let kept: String = client
        .query_one(
            "SELECT label FROM accounts WHERE account_id = $1",
            &[&"acct-2"],
        )
        .await
        .expect("read kept target-only account")
        .get(0);
    assert_eq!(kept, "Synthetic account 2");

    drop(client);
    connection_task.abort();
    let _ = connection_task.await;
    drop(store);
    drop(cluster);
}
