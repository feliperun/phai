#![cfg(feature = "test-support")]

use chrono::{DateTime, TimeZone, Utc};
use phai_core::import::bigquery::{
    import_source, import_source_with_batch_size, LATEST_SCHEMA_VERSION,
};
use phai_core::import::mapping::{
    check_live_columns, mapping_for_table, ColumnTarget, TABLE_MAPPINGS,
};
use phai_core::import::source::{ImportSource, MemoryImportSource, SourceRow};
use phai_core::storage::postgres::PostgresStore;
use phai_core::storage::FinanceStore;
use phai_core::test_support::postgres::PostgresCluster;
use rust_decimal::Decimal;
use serde_json::json;
use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::str::FromStr;

const BIGQUERY_SCHEMA_FILES: &[&str] = &[
    "001_initial.sql",
    "002_add_forecast.sql",
    "003_create_views.sql",
    "004_create_reporting_views.sql",
    "005_refine_reporting_views.sql",
    "006_harden.sql",
    "007_fix_credit_card_sign.sql",
    "008_exclude_internal_from_reports.sql",
    "009_fix_remaining_credit_card_sign.sql",
    "010_internal_categories_table.sql",
    "011_reclassify_internal_transfers.sql",
    "012_effective_transactions_view.sql",
    "013_display_labels_view.sql",
    "014_transaction_splits.sql",
    "015_reportable_transactions_view.sql",
    "016_update_reportable_legacy_filter.sql",
    "017_account_snapshots.sql",
    "018_category_budgets.sql",
    "019_enrichment.sql",
    "020_card_billing_cycle.sql",
    "021_card_open_now_fix.sql",
    "022_normalize_payment_status.sql",
    "023_consolidate_slug_dashes.sql",
    "024_revisar_fallback.sql",
    "025_streaming_to_assinaturas.sql",
    "026_cashback_as_expense_reduction.sql",
    "027_drop_phantom_account.sql",
    "028_amount_cents.sql",
    "029_amount_cents_views.sql",
    "030_dedup_cashflow_card_summary.sql",
    "031_amount_cents_views_fix.sql",
    "032_fix_reportable_dedup.sql",
    "033_transaction_anatomy.sql",
    "034_forecast_template.sql",
    "035_fix_card_summary_double_count.sql",
    "036_internal_same_person_transfer.sql",
    "037_cashflow_basis.sql",
    "038_reportable_ofx_dedup.sql",
    "039_card_summary_closing_boundary.sql",
    "040_transaction_tier.sql",
    "041_plan_scenario.sql",
    "042_reportable_installment_posted_dedup.sql",
    "043_reportable_ofx_day_shift.sql",
];

fn strip_line_comments(sql: &str) -> String {
    sql.lines()
        .map(|line| match line.find("--") {
            Some(index) => &line[..index],
            None => line,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn read_identifier(text: &str) -> (String, usize) {
    if let Some(rest) = text.strip_prefix('`') {
        if let Some(end) = rest.find('`') {
            let raw = &rest[..end];
            let name = raw.rsplit('.').next().unwrap_or(raw).trim().to_string();
            return (name, end + 2);
        }
    }
    let end = text
        .char_indices()
        .find(|(_, character)| {
            !(character.is_ascii_alphanumeric() || matches!(character, '_' | '$'))
        })
        .map(|(index, _)| index)
        .unwrap_or(text.len());
    (text[..end].to_string(), end)
}

fn parse_column_lines(body: &str) -> Vec<String> {
    let mut columns = Vec::new();
    for line in body.lines() {
        let line = line.trim().trim_end_matches(',').trim();
        if line.is_empty() {
            continue;
        }
        let upper = line.to_ascii_uppercase();
        if upper.starts_with("PRIMARY ")
            || upper.starts_with("FOREIGN ")
            || upper.starts_with("UNIQUE ")
            || upper.starts_with("CHECK ")
            || upper.starts_with("CONSTRAINT ")
        {
            continue;
        }
        let (column, _) = read_identifier(line);
        if !column.is_empty() && !columns.contains(&column) {
            columns.push(column);
        }
    }
    columns
}

fn parse_create_table(statement: &str) -> Option<(String, &str)> {
    let after_keyword = statement.strip_prefix("CREATE TABLE")?;
    let mut rest = after_keyword.trim_start();
    if rest.len() >= "IF NOT EXISTS".len()
        && rest[.."IF NOT EXISTS".len()].eq_ignore_ascii_case("IF NOT EXISTS")
    {
        rest = rest["IF NOT EXISTS".len()..].trim_start();
    }
    let (name, name_len) = read_identifier(rest);
    let after_name = rest[name_len..].trim_start();
    let open = after_name.find('(')?;
    let body = &after_name[open + 1..];
    let close = body.rfind(')')?;
    Some((name, &body[..close]))
}

fn parse_alter_add_column(statement: &str) -> Option<(String, String)> {
    let after_keyword = statement.strip_prefix("ALTER TABLE")?;
    let rest = after_keyword.trim_start();
    let (table, table_len) = read_identifier(rest);
    let after_table = &rest[table_len..];
    let lower = after_table.to_ascii_lowercase();
    let add_index = lower.find("add column")?;
    let after_add = after_table[add_index + "add column".len()..].trim_start();
    let after_guard = if after_add.len() >= "IF NOT EXISTS".len()
        && after_add[.."IF NOT EXISTS".len()].eq_ignore_ascii_case("IF NOT EXISTS")
    {
        after_add["IF NOT EXISTS".len()..].trim_start()
    } else {
        after_add
    };
    let (column, _) = read_identifier(after_guard);
    Some((table, column))
}

fn parse_bigquery_schema() -> BTreeMap<String, Vec<String>> {
    let schema_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../schema/bigquery");
    let mut tables: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for file_name in BIGQUERY_SCHEMA_FILES {
        let path = schema_dir.join(file_name);
        let sql = std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
        let cleaned = strip_line_comments(&sql);
        for statement in cleaned.split(';') {
            let trimmed = statement.trim();
            let upper = trimmed.to_ascii_uppercase();
            if upper.starts_with("CREATE TABLE") {
                if let Some((table, body)) = parse_create_table(trimmed) {
                    let entry = tables.entry(table).or_default();
                    for column in parse_column_lines(body) {
                        if !entry.contains(&column) {
                            entry.push(column);
                        }
                    }
                }
            } else if upper.starts_with("ALTER TABLE") {
                if let Some((table, column)) = parse_alter_add_column(trimmed) {
                    let entry = tables.entry(table).or_default();
                    if !entry.contains(&column) {
                        entry.push(column);
                    }
                }
            }
        }
    }
    tables
}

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
        ("label", Some("Synthetic account")),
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

#[tokio::test(flavor = "current_thread")]
async fn bigquery_import_decimal_money_round_trip_is_exact() {
    let cluster = PostgresCluster::start().expect("start throwaway Postgres cluster");
    let store = PostgresStore::new(cluster.url()).expect("create PostgresStore");
    let versions = postgres_schema_versions(&store).await;
    assert_eq!(
        versions.last().map(String::as_str),
        Some(LATEST_SCHEMA_VERSION),
        "latest Postgres migration must match the importer's required version"
    );
    record_versions(&store, &versions).await;

    let exact_amount = "1234567890123456.78";
    assert_ne!(
        exact_amount
            .parse::<f64>()
            .map(|value| format!("{value:.2}"))
            .unwrap_or_default(),
        exact_amount,
        "fixture must have more precision than an f64 can round-trip"
    );

    let source = MemoryImportSource::new().with_table(
        "forecast",
        mapping_columns("forecast"),
        vec![source_row(&[
            ("forecast_id", Some("fc-decimal-exact")),
            ("due_date", Some("2026-03-15")),
            ("description", Some("Synthetic exact decimal forecast")),
            ("amount", Some(exact_amount)),
            ("status", Some("ativo")),
            ("actor_id", Some("actor-decimal")),
            ("idempotency_key", Some("forecast:fc-decimal-exact")),
            ("metadata_json", Some("{}")),
            ("created_at", Some("2026-01-02T03:04:05Z")),
            ("updated_at", Some("2026-01-02T03:04:05Z")),
        ])],
    );

    let report = import_source(&source, cluster.url())
        .await
        .expect("import exact decimal forecast");
    assert_eq!(report.rows, 1);

    let (client, connection_task) = connect(&cluster).await;
    let row = client
        .query_one(
            "SELECT amount::text, actor_id FROM forecast WHERE forecast_id = $1",
            &[&"fc-decimal-exact"],
        )
        .await
        .expect("read imported forecast");
    let stored_text: String = row.get(0);
    let stored_amount = Decimal::from_str(&stored_text).expect("parse stored decimal");
    assert_eq!(
        stored_amount,
        Decimal::from_str(exact_amount).expect("parse fixture decimal"),
        "NUMERIC money must arrive exact, not through an f64"
    );
    assert_eq!(stored_text, exact_amount);
    let actor_id: String = row.get(1);
    assert_eq!(actor_id, "actor-decimal");

    drop(client);
    connection_task.abort();
    let _ = connection_task.await;
    drop(store);
    drop(cluster);
}

#[tokio::test(flavor = "current_thread")]
async fn bigquery_import_refuses_target_schema_version_not_latest() {
    let cluster = PostgresCluster::start().expect("start throwaway Postgres cluster");
    let store = PostgresStore::new(cluster.url()).expect("create PostgresStore");
    let versions = postgres_schema_versions(&store).await;
    for version in &versions {
        if version != LATEST_SCHEMA_VERSION {
            store
                .record_migration(version)
                .await
                .unwrap_or_else(|error| panic!("record {version}: {error}"));
        }
    }

    let source = MemoryImportSource::new().with_table(
        "accounts",
        mapping_columns("accounts"),
        vec![account_source_row("acct-refused")],
    );
    let error = import_source(&source, cluster.url())
        .await
        .expect_err("a target behind the latest schema version must be refused");
    let message = format!("{error:#}");
    assert!(
        message.contains(LATEST_SCHEMA_VERSION),
        "refusal should name the latest schema version: {message}"
    );
    assert!(
        message.to_lowercase().contains("schema"),
        "refusal should mention the target schema version: {message}"
    );

    let (client, connection_task) = connect(&cluster).await;
    let count: i64 = client
        .query_one("SELECT COUNT(*) FROM accounts", &[])
        .await
        .expect("count accounts")
        .get(0);
    assert_eq!(count, 0, "refused import must write nothing");

    drop(client);
    connection_task.abort();
    let _ = connection_task.await;
    drop(store);
    drop(cluster);
}

#[tokio::test(flavor = "current_thread")]
async fn bigquery_import_copies_rows_preserving_ids_timestamps_actors_and_audit_log() {
    let cluster = PostgresCluster::start().expect("start throwaway Postgres cluster");
    let store = PostgresStore::new(cluster.url()).expect("create PostgresStore");
    let versions = postgres_schema_versions(&store).await;
    record_versions(&store, &versions).await;

    let accounts = (1..=3)
        .map(|index| account_source_row(&format!("acct-{index}")))
        .collect::<Vec<_>>();
    let transaction_created = Utc
        .with_ymd_and_hms(2026, 2, 10, 12, 0, 0)
        .single()
        .expect("valid timestamp");
    let transaction_updated = Utc
        .with_ymd_and_hms(2026, 2, 11, 13, 30, 0)
        .single()
        .expect("valid timestamp");
    let audit_timestamp = Utc
        .with_ymd_and_hms(2026, 2, 12, 14, 45, 0)
        .single()
        .expect("valid timestamp");

    let source = MemoryImportSource::new()
        .with_table("accounts", mapping_columns("accounts"), accounts)
        .with_table(
            "transactions",
            mapping_columns("transactions"),
            vec![source_row(&[
                ("transaction_id", Some("tx-audit-1")),
                ("account_id", Some("acct-1")),
                ("transaction_date", Some("2026-02-10")),
                ("raw_description", Some("Synthetic raw description")),
                ("description", Some("Synthetic description")),
                ("amount", Some("-123.45")),
                ("tx_type", Some("debit")),
                ("category_source", Some("rule")),
                ("payment_status", Some("posted")),
                ("source", Some("pluggy")),
                ("actor_id", Some("actor-transaction")),
                ("idempotency_key", Some("pluggy:tx-audit-1")),
                ("metadata_json", Some("{\"origin\":\"synthetic\"}")),
                ("created_at", Some("2026-02-10T12:00:00Z")),
                ("updated_at", Some("2026-02-11T13:30:00Z")),
            ])],
        )
        .with_table(
            "audit_log",
            mapping_columns("audit_log"),
            vec![source_row(&[
                ("event_id", Some("evt-audit-1")),
                ("entity_type", Some("transaction")),
                ("entity_id", Some("tx-audit-1")),
                ("action", Some("update")),
                ("actor_id", Some("actor-audit")),
                ("event_timestamp", Some("2026-02-12T14:45:00Z")),
                ("idempotency_key", Some("audit:evt-audit-1")),
                ("diff_json", Some("{\"amount\":\"-123.45\"}")),
            ])],
        )
        .with_table(
            "transaction_splits",
            mapping_columns("transaction_splits"),
            vec![source_row(&[
                ("split_id", Some("split-audit-1")),
                ("parent_transaction_id", Some("tx-audit-1")),
                ("payload_hash", Some("synthetic-hash")),
                ("status", Some("confirmed")),
                ("source", Some("manual")),
                ("actor_id", Some("actor-split")),
                ("idempotency_key", Some("split:split-audit-1")),
                ("metadata_json", Some("{}")),
                ("created_at", Some("2026-02-12T15:00:00Z")),
                ("updated_at", Some("2026-02-12T15:00:00Z")),
            ])],
        );

    let report = import_source_with_batch_size(&source, cluster.url(), 2)
        .await
        .expect("import tables in foreign-key order in batches");
    assert_eq!(report.rows, 6);
    assert_eq!(
        report
            .tables
            .iter()
            .map(|table| table.table.as_str())
            .collect::<Vec<_>>(),
        vec![
            "accounts",
            "transactions",
            "audit_log",
            "transaction_splits"
        ],
        "tables must be copied in foreign-key-safe order"
    );
    let accounts_report = report
        .tables
        .iter()
        .find(|table| table.table == "accounts")
        .expect("accounts report");
    assert_eq!(
        accounts_report.batches, 2,
        "three rows at batch size 2 span two batches"
    );

    let (client, connection_task) = connect(&cluster).await;
    let account = client
        .query_one(
            "SELECT actor_id, created_at, updated_at FROM accounts WHERE account_id = $1",
            &[&"acct-2"],
        )
        .await
        .expect("read imported account");
    let account_actor: String = account.get(0);
    let account_created: DateTime<Utc> = account.get(1);
    let account_updated: DateTime<Utc> = account.get(2);
    assert_eq!(account_actor, "actor-account");
    assert_eq!(
        account_created,
        Utc.with_ymd_and_hms(2026, 1, 2, 3, 4, 5)
            .single()
            .expect("valid timestamp")
    );
    assert_eq!(
        account_updated,
        Utc.with_ymd_and_hms(2026, 1, 3, 4, 5, 6)
            .single()
            .expect("valid timestamp")
    );

    let transaction = client
        .query_one(
            "SELECT actor_id, amount::text, created_at, updated_at \
             FROM transactions WHERE transaction_id = $1",
            &[&"tx-audit-1"],
        )
        .await
        .expect("read imported transaction");
    let transaction_actor: String = transaction.get(0);
    let transaction_amount: String = transaction.get(1);
    let stored_created: DateTime<Utc> = transaction.get(2);
    let stored_updated: DateTime<Utc> = transaction.get(3);
    assert_eq!(transaction_actor, "actor-transaction");
    assert_eq!(transaction_amount, "-123.45");
    assert_eq!(stored_created, transaction_created);
    assert_eq!(stored_updated, transaction_updated);

    let audit = client
        .query_one(
            "SELECT actor_id, event_timestamp, diff_json FROM audit_log WHERE event_id = $1",
            &[&"evt-audit-1"],
        )
        .await
        .expect("read imported audit log");
    let audit_actor: String = audit.get(0);
    let stored_timestamp: DateTime<Utc> = audit.get(1);
    let diff_json: serde_json::Value = audit.get(2);
    assert_eq!(audit_actor, "actor-audit");
    assert_eq!(stored_timestamp, audit_timestamp);
    assert_eq!(diff_json, json!({"amount": "-123.45"}));

    let split_count: i64 = client
        .query_one(
            "SELECT COUNT(*) FROM transaction_splits WHERE split_id = $1",
            &[&"split-audit-1"],
        )
        .await
        .expect("count imported split")
        .get(0);
    assert_eq!(split_count, 1);

    drop(client);
    connection_task.abort();
    let _ = connection_task.await;
    drop(store);
    drop(cluster);
}

#[test]
fn bigquery_import_mapping_covers_every_declared_bigquery_column() {
    let live_tables = parse_bigquery_schema();
    assert!(!live_tables.is_empty());

    for (table, columns) in &live_tables {
        let mapping = mapping_for_table(table)
            .unwrap_or_else(|| panic!("BigQuery table {table} has no declared mapping"));
        for column in columns {
            let column_mapping = mapping.column(column).unwrap_or_else(|| {
                panic!("BigQuery column {table}.{column} is neither mapped nor dropped")
            });
            match column_mapping.target {
                ColumnTarget::Column(destination) => {
                    assert!(
                        !destination.is_empty(),
                        "empty destination for {table}.{column}"
                    );
                    assert_eq!(
                        destination, column,
                        "unexpected rename for {table}.{column}"
                    );
                }
                ColumnTarget::Dropped(reason) => {
                    assert!(
                        !reason.trim().is_empty(),
                        "dropped column {table}.{column} must state a reason"
                    );
                }
            }
        }
        for mapping_column in mapping.columns {
            assert!(
                columns
                    .iter()
                    .any(|column| column == mapping_column.source_column),
                "mapping declares {table}.{} which the BigQuery tree does not define",
                mapping_column.source_column
            );
        }
    }

    for mapping in TABLE_MAPPINGS {
        assert!(
            live_tables.contains_key(mapping.source_table),
            "mapping declares table {} which the BigQuery tree does not define",
            mapping.source_table
        );
    }
}

#[tokio::test]
async fn bigquery_import_refuses_extra_live_column_naming_table_and_column() {
    let mut source = MemoryImportSource::new();
    let columns = mapping_columns("transactions")
        .into_iter()
        .chain(std::iter::once("surprise_column".to_string()));
    source.set_table_columns("transactions", columns);

    let error = check_live_columns(&source)
        .await
        .expect_err("a live column outside the mapping must be refused");
    let message = format!("{error:#}");
    assert!(
        message.contains("transactions"),
        "refusal should name the table: {message}"
    );
    assert!(
        message.contains("surprise_column"),
        "refusal should name the column: {message}"
    );
}

#[tokio::test]
async fn bigquery_import_check_accepts_covered_live_columns() {
    let mut source = MemoryImportSource::new();
    for mapping in TABLE_MAPPINGS {
        source.set_table_columns(
            mapping.source_table,
            mapping
                .columns
                .iter()
                .map(|column| column.source_column.to_string()),
        );
    }

    check_live_columns(&source)
        .await
        .expect("declared mapping covers every live column");
}

#[tokio::test]
async fn bigquery_import_source_seam_is_read_only() {
    struct ReadOnlyProbe {
        inner: MemoryImportSource,
        reads: Cell<usize>,
    }

    #[async_trait::async_trait(?Send)]
    impl ImportSource for ReadOnlyProbe {
        async fn tables(&self) -> anyhow::Result<Vec<String>> {
            self.reads.set(self.reads.get() + 1);
            self.inner.tables().await
        }

        async fn columns(&self, table: &str) -> anyhow::Result<Vec<String>> {
            self.reads.set(self.reads.get() + 1);
            self.inner.columns(table).await
        }

        async fn rows(&self, table: &str) -> anyhow::Result<Vec<SourceRow>> {
            self.reads.set(self.reads.get() + 1);
            self.inner.rows(table).await
        }
    }

    let mut inner = MemoryImportSource::new();
    inner.set_table_columns("accounts", mapping_columns("accounts"));
    inner.set_rows(
        "accounts",
        vec![BTreeMap::from([
            ("account_id".to_string(), Some("acct-1".to_string())),
            ("owner".to_string(), Some("synthetic-owner".to_string())),
        ])],
    );
    let before = inner.clone();
    let probe = ReadOnlyProbe {
        inner,
        reads: Cell::new(0),
    };

    check_live_columns(&probe)
        .await
        .expect("read-only preflight succeeds");
    let rows = probe.inner.rows("accounts").await.expect("rows readable");
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0].get("account_id").and_then(|value| value.as_deref()),
        Some("acct-1")
    );
    assert!(
        probe.reads.get() >= 2,
        "preflight must read tables and live columns through the seam"
    );
    assert_eq!(
        probe.inner, before,
        "the read-only import source must never be mutated"
    );
}
