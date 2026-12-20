//! Declared BigQuery-to-Postgres column mapping and live-column refusal check.
//!
//! Every table and column defined by the historical `schema/bigquery/` tree is
//! listed here. A column either maps to a Postgres destination or is dropped
//! with a reason; there is no silent omission. Before copying, the importer
//! compares the source's live columns with this declaration and refuses to
//! start when the source exposes a column the mapping does not cover.

use super::source::ImportSource;
use anyhow::{bail, Result};

const SCHEMA_VERSIONS_DROPPED: &str = "Postgres schema_versions is owned by the \
Postgres migration runner; the target must already be at the latest version and \
BigQuery migration rows are not copied";
const AMOUNT_CENTS_DROPPED: &str =
    "Postgres derives transactions.amount_cents from amount through a generated column";

/// Where one BigQuery column goes in Postgres.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColumnTarget {
    /// Copied into the named Postgres column.
    Column(&'static str),
    /// Intentionally not copied; the reason explains why.
    Dropped(&'static str),
}

/// One declared BigQuery column and its destination or drop reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColumnMapping {
    pub source_column: &'static str,
    pub target: ColumnTarget,
    /// Value written when the source holds NULL but the Postgres column is
    /// NOT NULL; it matches that column's default.
    pub null_as: Option<&'static str>,
}

impl ColumnMapping {
    /// Map a source column onto a (possibly renamed) Postgres column.
    pub const fn column(source_column: &'static str, destination_column: &'static str) -> Self {
        Self {
            source_column,
            target: ColumnTarget::Column(destination_column),
            null_as: None,
        }
    }

    /// Declare that a source column is intentionally dropped, with a reason.
    pub const fn dropped(source_column: &'static str, reason: &'static str) -> Self {
        Self {
            source_column,
            target: ColumnTarget::Dropped(reason),
            null_as: None,
        }
    }

    /// Destination Postgres column, when this column is copied.
    pub const fn destination(&self) -> Option<&'static str> {
        match self.target {
            ColumnTarget::Column(destination) => Some(destination),
            ColumnTarget::Dropped(_) => None,
        }
    }

    /// Reason this column is dropped, when it is not copied.
    pub const fn drop_reason(&self) -> Option<&'static str> {
        match self.target {
            ColumnTarget::Column(_) => None,
            ColumnTarget::Dropped(reason) => Some(reason),
        }
    }
}

/// Declared mapping for one BigQuery table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TableMapping {
    pub source_table: &'static str,
    pub target_table: &'static str,
    pub primary_key: &'static str,
    pub columns: &'static [ColumnMapping],
}

impl TableMapping {
    /// Look up the declared mapping for a live source column.
    pub fn column(&self, source_column: &str) -> Option<&'static ColumnMapping> {
        self.columns
            .iter()
            .find(|column| column.source_column == source_column)
    }

    /// Whether the declaration covers this live source column, either with a
    /// destination or as an explicitly dropped column.
    pub fn covers(&self, source_column: &str) -> bool {
        self.column(source_column).is_some()
    }
}

const fn col(source_column: &'static str) -> ColumnMapping {
    ColumnMapping::column(source_column, source_column)
}

/// A copied column whose NULL source values become `fallback`, the Postgres
/// column's default, because the target is NOT NULL and BigQuery is not.
const fn col_null_as(source_column: &'static str, fallback: &'static str) -> ColumnMapping {
    ColumnMapping {
        null_as: Some(fallback),
        ..ColumnMapping::column(source_column, source_column)
    }
}

const fn dropped(source_column: &'static str, reason: &'static str) -> ColumnMapping {
    ColumnMapping::dropped(source_column, reason)
}

/// Every BigQuery table in foreign-key-safe copy order.
pub const TABLE_MAPPINGS: &[TableMapping] = &[
    TableMapping {
        source_table: "schema_versions",
        target_table: "schema_versions",
        primary_key: "version",
        columns: &[
            dropped("version", SCHEMA_VERSIONS_DROPPED),
            dropped("applied_at", SCHEMA_VERSIONS_DROPPED),
        ],
    },
    TableMapping {
        source_table: "accounts",
        target_table: "accounts",
        primary_key: "account_id",
        columns: &[
            col("account_id"),
            col("owner"),
            col("account_type"),
            col("bank"),
            col("label"),
            col("pluggy_account_id"),
            col("pluggy_item_id"),
            col("status"),
            col("actor_id"),
            col("idempotency_key"),
            col("metadata_json"),
            col("created_at"),
            col("updated_at"),
        ],
    },
    TableMapping {
        source_table: "categories",
        target_table: "categories",
        primary_key: "category_id",
        columns: &[
            col("category_id"),
            col("name"),
            col("parent_category_id"),
            col("metadata_json"),
            col("actor_id"),
            col("updated_at"),
        ],
    },
    TableMapping {
        source_table: "internal_categories",
        target_table: "internal_categories",
        primary_key: "category_id",
        columns: &[col("category_id")],
    },
    TableMapping {
        source_table: "rules",
        target_table: "rules",
        primary_key: "rule_id",
        columns: &[
            col("rule_id"),
            col("body"),
            col("status"),
            col("actor_id"),
            col("idempotency_key"),
            col("created_at"),
            col("updated_at"),
        ],
    },
    TableMapping {
        source_table: "transactions",
        target_table: "transactions",
        primary_key: "transaction_id",
        columns: &[
            col("transaction_id"),
            col("account_id"),
            col("transaction_date"),
            col("description"),
            col("amount"),
            col("tx_type"),
            col("category_id"),
            col("category_source"),
            col("context"),
            col("payment_status"),
            col("source"),
            col("actor_id"),
            col("idempotency_key"),
            col("metadata_json"),
            col("created_at"),
            col("updated_at"),
            dropped("amount_cents", AMOUNT_CENTS_DROPPED),
            col_null_as("raw_description", ""),
            col("merchant_name"),
            col("purpose"),
            col("classifier_trace"),
            col("enrichment_attempted_at"),
        ],
    },
    TableMapping {
        source_table: "audit_log",
        target_table: "audit_log",
        primary_key: "event_id",
        columns: &[
            col("event_id"),
            col("entity_type"),
            col("entity_id"),
            col("action"),
            col("actor_id"),
            col("event_timestamp"),
            col("idempotency_key"),
            col("diff_json"),
        ],
    },
    TableMapping {
        source_table: "forecast_template",
        target_table: "forecast_template",
        primary_key: "template_id",
        columns: &[
            col("template_id"),
            col("kind"),
            col("description"),
            col("merchant_pattern"),
            col("category_id"),
            col("account_id"),
            col("amount"),
            col("amount_lower"),
            col("amount_upper"),
            col("cadence"),
            col("next_due_day"),
            col("start_date"),
            col("end_date"),
            col("remaining_count"),
            col("source"),
            col("confidence"),
            col("status"),
            col("metadata_json"),
            col("actor_id"),
            col("idempotency_key"),
            col("created_at"),
            col("updated_at"),
        ],
    },
    TableMapping {
        source_table: "forecast",
        target_table: "forecast",
        primary_key: "forecast_id",
        columns: &[
            col("forecast_id"),
            col("due_date"),
            col("description"),
            col("amount"),
            col("category_id"),
            col("account_id"),
            col("status"),
            col("recurrence"),
            col("actor_id"),
            col("idempotency_key"),
            col("metadata_json"),
            col("created_at"),
            col("updated_at"),
            col("template_id"),
            col("realized_transaction_id"),
            col("realized_at"),
        ],
    },
    TableMapping {
        source_table: "plan_scenario",
        target_table: "plan_scenario",
        primary_key: "scenario_id",
        columns: &[
            col("scenario_id"),
            col("name"),
            col("description"),
            col("status"),
            col("promoted_at"),
            col("metadata_json"),
            col("actor_id"),
            col("idempotency_key"),
            col("created_at"),
            col("updated_at"),
        ],
    },
    TableMapping {
        source_table: "plan_change",
        target_table: "plan_change",
        primary_key: "change_id",
        columns: &[
            col("change_id"),
            col("scenario_id"),
            col("kind"),
            col("target_forecast_id"),
            col("target_template_id"),
            col("month"),
            col("effective_from"),
            col("amount"),
            col("months_count"),
            col("description"),
            col("category_id"),
            col("account_id"),
            col("status"),
            col("payload_json"),
            col("actor_id"),
            col("idempotency_key"),
            col("created_at"),
            col("updated_at"),
        ],
    },
    TableMapping {
        source_table: "account_snapshots",
        target_table: "account_snapshots",
        primary_key: "snapshot_id",
        columns: &[
            col("snapshot_id"),
            col("account_id"),
            col("snapshot_date"),
            col("balance"),
            col("credit_limit"),
            col("currency_code"),
            col("source"),
            col("actor_id"),
            col("idempotency_key"),
            col_null_as("metadata_json", "{}"),
            col("created_at"),
        ],
    },
    TableMapping {
        source_table: "category_budgets",
        target_table: "category_budgets",
        primary_key: "budget_id",
        columns: &[
            col("budget_id"),
            col("category_id"),
            col("subcategory_id"),
            col("month_ref"),
            col("amount"),
            col("alert_threshold_pct"),
            col("actor_id"),
            col("idempotency_key"),
            col("created_at"),
            col("updated_at"),
        ],
    },
    TableMapping {
        source_table: "transaction_splits",
        target_table: "transaction_splits",
        primary_key: "split_id",
        columns: &[
            col("split_id"),
            col("parent_transaction_id"),
            col("payload_hash"),
            col("status"),
            col("source"),
            col("notes"),
            col("actor_id"),
            col("idempotency_key"),
            col("metadata_json"),
            col("created_at"),
            col("updated_at"),
        ],
    },
    TableMapping {
        source_table: "transaction_split_lines",
        target_table: "transaction_split_lines",
        primary_key: "split_line_id",
        columns: &[
            col("split_line_id"),
            col("split_id"),
            col("parent_transaction_id"),
            col("line_index"),
            col("description"),
            col("amount"),
            col("category_id"),
            col("category_source"),
            col("context"),
            col("status"),
            col("actor_id"),
            col("idempotency_key"),
            col("metadata_json"),
            col("created_at"),
            col("updated_at"),
        ],
    },
    TableMapping {
        source_table: "split_review_policies",
        target_table: "split_review_policies",
        primary_key: "policy_id",
        columns: &[
            col("policy_id"),
            col("name"),
            col("match_type"),
            col("match_value"),
            col("min_abs_amount"),
            col("status"),
            col("actor_id"),
            col("idempotency_key"),
            col("metadata_json"),
            col("created_at"),
            col("updated_at"),
        ],
    },
    TableMapping {
        source_table: "receipt_items",
        target_table: "receipt_items",
        primary_key: "receipt_item_id",
        columns: &[
            col("receipt_item_id"),
            col("parent_transaction_id"),
            col("split_id"),
            col("split_line_id"),
            col("item_index"),
            col("description"),
            col("quantity"),
            col("unit"),
            col("unit_price"),
            col("total_price"),
            col("code"),
            col("store_name"),
            col("status"),
            col("actor_id"),
            col("idempotency_key"),
            col("metadata_json"),
            col("created_at"),
            col("updated_at"),
        ],
    },
    TableMapping {
        source_table: "transaction_tier",
        target_table: "transaction_tier",
        primary_key: "transaction_id",
        columns: &[
            col("transaction_id"),
            col("tier"),
            col("actor_id"),
            col("idempotency_key"),
            col("updated_at"),
        ],
    },
];

/// Look up the declared mapping for a BigQuery table.
pub fn mapping_for_table(table: &str) -> Option<&'static TableMapping> {
    TABLE_MAPPINGS
        .iter()
        .find(|mapping| mapping.source_table == table)
}

/// Check one table's live columns against its declared mapping.
///
/// Refuses with an error naming both the table and the first uncovered column.
pub fn check_table_live_columns(table: &str, live_columns: &[String]) -> Result<()> {
    let Some(mapping) = mapping_for_table(table) else {
        bail!("recusando importação: tabela BigQuery sem mapeamento declarado: {table}");
    };
    for column in live_columns {
        if !mapping.covers(column) {
            bail!(
                "recusando importação: tabela BigQuery {table} tem coluna viva sem mapeamento: {column}"
            );
        }
    }
    Ok(())
}

/// Refuse to start when any live source column is not covered by the mapping.
///
/// The source is read-only: this only calls [`ImportSource::tables`] and
/// [`ImportSource::columns`].
pub async fn check_live_columns<S: ImportSource + ?Sized>(source: &S) -> Result<()> {
    for table in source.tables().await? {
        if !TABLE_MAPPINGS
            .iter()
            .any(|mapping| mapping.source_table == table)
        {
            bail!("recusando importação: tabela BigQuery sem mapeamento declarado: {table}");
        }
        let live_columns = source.columns(&table).await?;
        check_table_live_columns(&table, &live_columns)?;
    }
    Ok(())
}
