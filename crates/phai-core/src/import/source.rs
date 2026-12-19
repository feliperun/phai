//! Read-only seam between the BigQuery import and its data sources.
//!
//! The importer only ever reads from a source. There is deliberately no write
//! operation on [`ImportSource`], so a source can never be modified by the
//! import path.

use super::mapping::mapping_for_table;
use anyhow::{anyhow, Result};
use async_trait::async_trait;
use std::collections::BTreeMap;

/// One row read from an import source, keyed by live column name.
///
/// Values are carried as text: NULL is `None`, money is a decimal string or an
/// integer number of cents, dates/timestamps are ISO-8601 strings and JSON is a
/// JSON string. Money never crosses this seam as a floating-point number.
pub type SourceRow = BTreeMap<String, Option<String>>;

/// Read-only source of tables and rows for the BigQuery-to-Postgres import.
///
/// Production uses the BigQuery client (`BigQueryStore`); tests use
/// [`MemoryImportSource`]. Every method is a read: there is no write method.
#[async_trait(?Send)]
pub trait ImportSource {
    /// Tables exposed by the source.
    async fn tables(&self) -> Result<Vec<String>>;

    /// Live column names for `table`.
    async fn columns(&self, table: &str) -> Result<Vec<String>>;

    /// Rows of `table`, ordered by its primary key when known.
    async fn rows(&self, table: &str) -> Result<Vec<SourceRow>>;
}

/// In-memory [`ImportSource`] used by tests.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MemoryImportSource {
    tables: BTreeMap<String, MemoryTable>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct MemoryTable {
    columns: Vec<String>,
    rows: Vec<SourceRow>,
}

impl MemoryImportSource {
    /// Create an empty source.
    pub fn new() -> Self {
        Self::default()
    }

    /// Replace the live column list for `table`, creating it when absent.
    pub fn set_table_columns<I, S>(&mut self, table: &str, columns: I)
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let entry = self.tables.entry(table.to_string()).or_default();
        entry.columns = columns.into_iter().map(Into::into).collect();
    }

    /// Append a live column to `table` when it is not already present.
    pub fn add_column(&mut self, table: &str, column: &str) {
        let entry = self.tables.entry(table.to_string()).or_default();
        if !entry.columns.iter().any(|existing| existing == column) {
            entry.columns.push(column.to_string());
        }
    }

    /// Replace the rows stored for `table`, creating it when absent.
    pub fn set_rows(&mut self, table: &str, rows: Vec<SourceRow>) {
        self.tables.entry(table.to_string()).or_default().rows = rows;
    }

    /// Append one row to `table`, creating it when absent.
    pub fn insert_row(&mut self, table: &str, row: SourceRow) {
        self.tables
            .entry(table.to_string())
            .or_default()
            .rows
            .push(row);
    }

    /// Builder helper: set a table's columns and rows in one call.
    pub fn with_table<I, S>(mut self, table: &str, columns: I, rows: Vec<SourceRow>) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.set_table_columns(table, columns);
        self.set_rows(table, rows);
        self
    }
}

#[async_trait(?Send)]
impl ImportSource for MemoryImportSource {
    async fn tables(&self) -> Result<Vec<String>> {
        Ok(self.tables.keys().cloned().collect())
    }

    async fn columns(&self, table: &str) -> Result<Vec<String>> {
        self.tables
            .get(table)
            .map(|entry| entry.columns.clone())
            .ok_or_else(|| anyhow!("tabela de importação desconhecida: {table}"))
    }

    async fn rows(&self, table: &str) -> Result<Vec<SourceRow>> {
        let entry = self
            .tables
            .get(table)
            .ok_or_else(|| anyhow!("tabela de importação desconhecida: {table}"))?;
        let mut rows = entry.rows.clone();
        if let Some(mapping) = mapping_for_table(table) {
            rows.sort_by(|left, right| {
                source_key(left, mapping.primary_key).cmp(source_key(right, mapping.primary_key))
            });
        }
        Ok(rows)
    }
}

fn source_key<'a>(row: &'a SourceRow, column: &str) -> &'a str {
    row.get(column)
        .and_then(|value| value.as_deref())
        .unwrap_or("")
}
