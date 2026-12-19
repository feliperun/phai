#![cfg(feature = "test-support")]

use phai_core::import::mapping::{
    check_live_columns, mapping_for_table, ColumnTarget, TABLE_MAPPINGS,
};
use phai_core::import::source::{ImportSource, MemoryImportSource, SourceRow};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::PathBuf;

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
