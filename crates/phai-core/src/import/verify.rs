//! Table-by-table verification of the BigQuery-to-Postgres import.
//!
//! The verifier reads the source through the same read-only [`ImportSource`]
//! seam as the importer and compares it with the Postgres target table by
//! table: total row counts, a SHA-256 hash of the sorted primary keys, and for
//! money tables the row count and the sum of the amount in cents per month and
//! per account. The report contains only counts, sums and hashes, and every
//! connection URL it carries is password-masked.
//!
//! [`VerificationReport::render`] prints one line per table and
//! [`VerificationReport::exit_code`] / [`VerificationReport::ensure_clean`]
//! expose a non-zero/failed result when any difference is found.

use super::bigquery::{connect_target, quote_identifier};
use super::mapping::{mapping_for_table, ColumnTarget, TableMapping, TABLE_MAPPINGS};
use super::source::{ImportSource, SourceRow};
use anyhow::{anyhow, bail, Context, Result};
use chrono::DateTime;
use rust_decimal::Decimal;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use tokio_postgres::Client;

/// Bucket key for the per-month, per-account money verification.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct MoneyBucketKey {
    pub month: String,
    pub account: String,
}

/// Number of rows and summed amount in cents for one money bucket.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MoneyBucket {
    pub count: u64,
    pub cents: i128,
}

/// One detected difference for a table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Difference {
    RowCount {
        source: u64,
        target: u64,
    },
    PrimaryKeyHash {
        source: String,
        target: String,
    },
    MoneyCount {
        month: String,
        account: String,
        source: u64,
        target: u64,
    },
    MoneySum {
        month: String,
        account: String,
        source: i128,
        target: i128,
    },
}

impl Difference {
    /// Short, stable name of the kind of difference.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::RowCount { .. } => "row_count",
            Self::PrimaryKeyHash { .. } => "primary_key_hash",
            Self::MoneyCount { .. } => "money_count",
            Self::MoneySum { .. } => "money_sum",
        }
    }
}

/// Money verification for one table: aggregate counts/sums and the bucket maps
/// used to detect per-month, per-account differences.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TableMoneyVerification {
    pub source_count: u64,
    pub target_count: u64,
    pub source_cents: i128,
    pub target_cents: i128,
    pub source_buckets: BTreeMap<MoneyBucketKey, MoneyBucket>,
    pub target_buckets: BTreeMap<MoneyBucketKey, MoneyBucket>,
}

/// Verification result for one mapped table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableVerification {
    pub table: String,
    pub source_rows: u64,
    pub target_rows: u64,
    pub source_key_hash: String,
    pub target_key_hash: String,
    pub money: Option<TableMoneyVerification>,
    pub differences: Vec<Difference>,
}

impl TableVerification {
    /// Whether any kind of difference was found for this table.
    pub fn has_differences(&self) -> bool {
        !self.differences.is_empty()
    }

    /// Distinct difference kinds in detection order.
    pub fn difference_kinds(&self) -> Vec<&'static str> {
        let mut kinds = Vec::new();
        for difference in &self.differences {
            let kind = difference.kind();
            if !kinds.contains(&kind) {
                kinds.push(kind);
            }
        }
        kinds
    }

    fn difference_summary(&self) -> String {
        if self.has_differences() {
            self.difference_kinds().join(",")
        } else {
            "none".to_string()
        }
    }
}

/// Complete verification result for a source/target pair.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VerificationReport {
    /// Target connection URL with any password masked.
    pub target: String,
    pub tables: Vec<TableVerification>,
}

impl VerificationReport {
    /// Build a report from a masked target URL and its table results.
    pub fn new(target: String, tables: Vec<TableVerification>) -> Self {
        Self { target, tables }
    }

    /// Whether any table has a difference.
    pub fn has_differences(&self) -> bool {
        self.tables.iter().any(TableVerification::has_differences)
    }

    /// Whether every table matched.
    pub fn is_clean(&self) -> bool {
        !self.has_differences()
    }

    /// Process exit code for a standalone verification: 0 clean, 1 on any
    /// difference.
    pub fn exit_code(&self) -> i32 {
        if self.has_differences() {
            1
        } else {
            0
        }
    }

    /// Look up one table's result by source table name.
    pub fn table(&self, table: &str) -> Option<&TableVerification> {
        self.tables.iter().find(|entry| entry.table == table)
    }

    /// One header line plus one line per table. Shows only counts, sums and
    /// hashes, with the target connection URL password masked.
    pub fn render(&self) -> String {
        let differing = self
            .tables
            .iter()
            .filter(|table| table.has_differences())
            .count();
        let mut output = String::new();
        let _ = writeln!(
            output,
            "verification target={} status={} tables={} tables_with_differences={}",
            self.target,
            if self.has_differences() { "DIFF" } else { "ok" },
            self.tables.len(),
            differing
        );
        for table in &self.tables {
            let _ = write!(
                output,
                "table={} status={} rows={}/{} key_hash={}/{}",
                table.table,
                if table.has_differences() {
                    "DIFF"
                } else {
                    "ok"
                },
                table.source_rows,
                table.target_rows,
                table.source_key_hash,
                table.target_key_hash
            );
            if let Some(money) = &table.money {
                let _ = write!(
                    output,
                    " money_count={}/{} money_cents={}/{}",
                    money.source_count, money.target_count, money.source_cents, money.target_cents
                );
            }
            let _ = writeln!(output, " diffs={}", table.difference_summary());
        }
        output
    }

    /// Write [`Self::render`] to an arbitrary writer.
    pub fn write_to<W: std::io::Write>(&self, writer: &mut W) -> std::io::Result<()> {
        writer.write_all(self.render().as_bytes())
    }

    /// Return an error naming every differing table and kind when the report is
    /// not clean.
    pub fn ensure_clean(&self) -> Result<()> {
        if !self.has_differences() {
            return Ok(());
        }
        let mut details = String::new();
        for table in self.tables.iter().filter(|table| table.has_differences()) {
            let _ = writeln!(
                details,
                "table={} kind={} rows={}/{} key_hash={}/{}",
                table.table,
                table.difference_summary(),
                table.source_rows,
                table.target_rows,
                table.source_key_hash,
                table.target_key_hash
            );
        }
        bail!(
            "verificação encontrou diferenças entre origem e destino (target={}):\n{}",
            self.target,
            details.trim_end()
        );
    }
}

/// Mask the password in a connection URL, both in authority userinfo and in a
/// `password=` query parameter, without touching the rest of the URL.
pub fn mask_connection_url(url: &str) -> String {
    let (base, query) = match url.split_once('?') {
        Some((base, query)) => (base, Some(query)),
        None => (url, None),
    };
    let base = mask_authority_password(base);
    match query {
        None => base,
        Some(query) => {
            let masked_query = query
                .split('&')
                .map(|pair| match pair.split_once('=') {
                    Some((key, _)) if is_password_parameter(key) => format!("{key}=***"),
                    _ => pair.to_string(),
                })
                .collect::<Vec<_>>()
                .join("&");
            format!("{base}?{masked_query}")
        }
    }
}

/// Alias for [`mask_connection_url`].
pub fn mask_database_url(url: &str) -> String {
    mask_connection_url(url)
}

/// Render a report while replacing its target with the masked `target_url`.
pub fn render_verification(report: &VerificationReport, target_url: &str) -> String {
    let mut copy = report.clone();
    copy.target = mask_connection_url(target_url);
    copy.render()
}

fn is_password_parameter(key: &str) -> bool {
    key.to_ascii_lowercase().contains("password")
}

fn mask_authority_password(url: &str) -> String {
    let Some(scheme_end) = url.find("://") else {
        return url.to_string();
    };
    let authority_start = scheme_end + 3;
    let rest = &url[authority_start..];
    let authority_end = rest.find('/').unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let Some(at) = authority.rfind('@') else {
        return url.to_string();
    };
    let userinfo = &authority[..at];
    let Some(colon) = userinfo.find(':') else {
        return url.to_string();
    };
    let masked_authority = format!("{}:***{}", &userinfo[..colon], &authority[at..]);
    format!(
        "{}{}{}",
        &url[..authority_start],
        masked_authority,
        &rest[authority_end..]
    )
}

/// Verify every mapped table between `source` and the Postgres database at
/// `target_url`. Differences are returned in the report; use
/// [`VerificationReport::ensure_clean`], [`VerificationReport::exit_code`] or
/// [`verify_source_checked`] to turn them into a failure.
pub async fn verify_source<S: ImportSource + ?Sized>(
    source: &S,
    target_url: &str,
) -> Result<VerificationReport> {
    let (client, connection_task) = connect_target(target_url).await?;
    let result = verify_with_client(source, &client).await;
    connection_task.abort();
    let _ = connection_task.await;
    let tables = result?;
    Ok(VerificationReport::new(
        mask_connection_url(target_url),
        tables,
    ))
}

/// Verify and fail when any table differs.
pub async fn verify_source_checked<S: ImportSource + ?Sized>(
    source: &S,
    target_url: &str,
) -> Result<VerificationReport> {
    let report = verify_source(source, target_url).await?;
    report.ensure_clean()?;
    Ok(report)
}

pub(crate) async fn verify_with_client<S: ImportSource + ?Sized>(
    source: &S,
    client: &Client,
) -> Result<Vec<TableVerification>> {
    let source_tables: BTreeSet<String> = source.tables().await?.into_iter().collect();
    for table in &source_tables {
        if mapping_for_table(table).is_none() {
            bail!("recusando verificação: tabela de origem sem mapeamento declarado: {table}");
        }
    }
    let mut tables = Vec::new();
    for mapping in TABLE_MAPPINGS {
        let has_destination = mapping
            .columns
            .iter()
            .any(|column| matches!(column.target, ColumnTarget::Column(_)));
        if !has_destination || !source_tables.contains(mapping.source_table) {
            continue;
        }
        let rows = source.rows(mapping.source_table).await?;
        tables.push(verify_table(client, mapping, rows).await?);
    }
    Ok(tables)
}

async fn verify_table(
    client: &Client,
    mapping: &TableMapping,
    rows: Vec<SourceRow>,
) -> Result<TableVerification> {
    let source_rows = rows.len() as u64;
    let mut source_keys = source_primary_keys(&rows, mapping);
    let source_key_hash = primary_key_hash(&mut source_keys);

    let mut target_keys = target_primary_keys(client, mapping).await?;
    let target_rows = target_keys.len() as u64;
    let target_key_hash = primary_key_hash(&mut target_keys);

    let mut differences = Vec::new();
    if source_rows != target_rows {
        differences.push(Difference::RowCount {
            source: source_rows,
            target: target_rows,
        });
    }
    if source_key_hash != target_key_hash {
        differences.push(Difference::PrimaryKeyHash {
            source: source_key_hash.clone(),
            target: target_key_hash.clone(),
        });
    }

    let money = match money_spec(mapping.source_table) {
        Some(spec) => {
            let source_buckets = source_money_buckets(&rows, spec)?;
            let target_buckets = target_money_buckets(client, spec).await?;
            let (source_count, source_cents) = bucket_totals(&source_buckets);
            let (target_count, target_cents) = bucket_totals(&target_buckets);
            let keys: BTreeSet<MoneyBucketKey> = source_buckets
                .keys()
                .chain(target_buckets.keys())
                .cloned()
                .collect();
            for key in keys {
                let source_bucket = source_buckets.get(&key).cloned().unwrap_or_default();
                let target_bucket = target_buckets.get(&key).cloned().unwrap_or_default();
                if source_bucket.count != target_bucket.count {
                    differences.push(Difference::MoneyCount {
                        month: key.month.clone(),
                        account: key.account.clone(),
                        source: source_bucket.count,
                        target: target_bucket.count,
                    });
                }
                if source_bucket.cents != target_bucket.cents {
                    differences.push(Difference::MoneySum {
                        month: key.month,
                        account: key.account,
                        source: source_bucket.cents,
                        target: target_bucket.cents,
                    });
                }
            }
            Some(TableMoneyVerification {
                source_count,
                target_count,
                source_cents,
                target_cents,
                source_buckets,
                target_buckets,
            })
        }
        None => None,
    };

    Ok(TableVerification {
        table: mapping.source_table.to_string(),
        source_rows,
        target_rows,
        source_key_hash,
        target_key_hash,
        money,
        differences,
    })
}

fn source_primary_keys(rows: &[SourceRow], mapping: &TableMapping) -> Vec<String> {
    rows.iter()
        .map(|row| {
            row.get(mapping.primary_key)
                .and_then(|value| value.as_deref())
                .unwrap_or("")
                .to_string()
        })
        .collect()
}

async fn target_primary_keys(client: &Client, mapping: &TableMapping) -> Result<Vec<String>> {
    let sql = format!(
        "SELECT {}::text FROM {}",
        quote_identifier(mapping.primary_key),
        quote_identifier(mapping.target_table)
    );
    let rows = client.query(sql.as_str(), &[]).await.with_context(|| {
        format!(
            "ler chaves primárias da tabela de destino {} para verificação",
            mapping.target_table
        )
    })?;
    let mut keys = Vec::with_capacity(rows.len());
    for row in rows {
        keys.push(row.try_get::<_, String>(0)?);
    }
    Ok(keys)
}

fn primary_key_hash(keys: &mut Vec<String>) -> String {
    keys.sort();
    let mut hasher = Sha256::new();
    for key in keys {
        hasher.update((key.len() as u64).to_be_bytes());
        hasher.update(key.as_bytes());
    }
    hex::encode(hasher.finalize())
}

#[derive(Debug, Clone, Copy)]
enum MonthKind {
    Date,
    Text,
    Timestamp,
}

#[derive(Debug, Clone, Copy)]
struct MoneySpec {
    table: &'static str,
    amount_column: &'static str,
    cents_column: Option<&'static str>,
    month_column: &'static str,
    month_kind: MonthKind,
    account_column: Option<&'static str>,
}

const MONEY_SPECS: &[MoneySpec] = &[
    MoneySpec {
        table: "transactions",
        amount_column: "amount",
        cents_column: Some("amount_cents"),
        month_column: "transaction_date",
        month_kind: MonthKind::Date,
        account_column: Some("account_id"),
    },
    MoneySpec {
        table: "forecast",
        amount_column: "amount",
        cents_column: None,
        month_column: "due_date",
        month_kind: MonthKind::Date,
        account_column: Some("account_id"),
    },
    MoneySpec {
        table: "forecast_template",
        amount_column: "amount",
        cents_column: None,
        month_column: "start_date",
        month_kind: MonthKind::Date,
        account_column: Some("account_id"),
    },
    MoneySpec {
        table: "plan_change",
        amount_column: "amount",
        cents_column: None,
        month_column: "month",
        month_kind: MonthKind::Text,
        account_column: Some("account_id"),
    },
    MoneySpec {
        table: "category_budgets",
        amount_column: "amount",
        cents_column: None,
        month_column: "month_ref",
        month_kind: MonthKind::Text,
        account_column: None,
    },
    MoneySpec {
        table: "account_snapshots",
        amount_column: "balance",
        cents_column: None,
        month_column: "snapshot_date",
        month_kind: MonthKind::Date,
        account_column: Some("account_id"),
    },
    MoneySpec {
        table: "transaction_split_lines",
        amount_column: "amount",
        cents_column: None,
        month_column: "created_at",
        month_kind: MonthKind::Timestamp,
        account_column: None,
    },
    MoneySpec {
        table: "split_review_policies",
        amount_column: "min_abs_amount",
        cents_column: None,
        month_column: "created_at",
        month_kind: MonthKind::Timestamp,
        account_column: None,
    },
    MoneySpec {
        table: "receipt_items",
        amount_column: "total_price",
        cents_column: None,
        month_column: "created_at",
        month_kind: MonthKind::Timestamp,
        account_column: None,
    },
];

fn money_spec(table: &str) -> Option<&'static MoneySpec> {
    MONEY_SPECS.iter().find(|spec| spec.table == table)
}

fn source_money_buckets(
    rows: &[SourceRow],
    spec: &MoneySpec,
) -> Result<BTreeMap<MoneyBucketKey, MoneyBucket>> {
    let mut buckets: BTreeMap<MoneyBucketKey, MoneyBucket> = BTreeMap::new();
    for row in rows {
        let key = MoneyBucketKey {
            month: source_month(row, spec)?,
            account: spec
                .account_column
                .and_then(|column| row.get(column))
                .and_then(|value| value.as_deref())
                .unwrap_or("")
                .to_string(),
        };
        let cents = source_amount_cents(row, spec)?;
        let bucket = buckets.entry(key).or_default();
        bucket.count += 1;
        bucket.cents += cents;
    }
    Ok(buckets)
}

fn source_month(row: &SourceRow, spec: &MoneySpec) -> Result<String> {
    let raw = row
        .get(spec.month_column)
        .and_then(|value| value.as_deref())
        .unwrap_or("")
        .trim();
    if raw.is_empty() {
        return Ok(String::new());
    }
    match spec.month_kind {
        MonthKind::Date | MonthKind::Text => Ok(raw.chars().take(7).collect()),
        MonthKind::Timestamp => match DateTime::parse_from_rfc3339(raw) {
            Ok(value) => Ok(value
                .with_timezone(&chrono::Utc)
                .format("%Y-%m")
                .to_string()),
            Err(_) => Ok(raw.chars().take(7).collect()),
        },
    }
}

fn source_amount_cents(row: &SourceRow, spec: &MoneySpec) -> Result<i128> {
    if let Some(cents_column) = spec.cents_column {
        if let Some(value) = row.get(cents_column).and_then(|value| value.as_deref()) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return trimmed.parse::<i128>().with_context(|| {
                    format!(
                        "centavos inválidos na coluna {} da tabela {}: {value}",
                        cents_column, spec.table
                    )
                });
            }
        }
    }
    let Some(raw) = row
        .get(spec.amount_column)
        .and_then(|value| value.as_deref())
    else {
        return Ok(0);
    };
    if raw.trim().is_empty() {
        return Ok(0);
    }
    let decimal = crate::models::decimal_from_str(raw).with_context(|| {
        format!(
            "valor monetário inválido na coluna {} da tabela {}: {raw}",
            spec.amount_column, spec.table
        )
    })?;
    decimal_to_cents(decimal)
}

fn decimal_to_cents(value: Decimal) -> Result<i128> {
    let rounded = (value * Decimal::from(100)).round_dp(0);
    decimal_integer(rounded, value)
}

fn decimal_integer(rounded: Decimal, original: impl std::fmt::Display) -> Result<i128> {
    let scale = rounded.scale();
    let factor = 10_i128
        .checked_pow(scale)
        .ok_or_else(|| anyhow!("valor monetário fora do intervalo: {original}"))?;
    let mantissa = rounded.mantissa();
    if mantissa % factor != 0 {
        bail!("valor monetário não é inteiro em centavos: {original}");
    }
    Ok(mantissa / factor)
}

async fn target_money_buckets(
    client: &Client,
    spec: &MoneySpec,
) -> Result<BTreeMap<MoneyBucketKey, MoneyBucket>> {
    let month_column = quote_identifier(spec.month_column);
    let month_expr = match spec.month_kind {
        MonthKind::Date => format!("to_char({month_column}, 'YYYY-MM')"),
        MonthKind::Text => format!("SUBSTRING(TRIM({month_column}::text) FROM 1 FOR 7)"),
        MonthKind::Timestamp => {
            format!("to_char({month_column} AT TIME ZONE 'UTC', 'YYYY-MM')")
        }
    };
    let account_expr = match spec.account_column {
        Some(column) => format!("COALESCE({}::text, '')", quote_identifier(column)),
        None => "''".to_string(),
    };
    let amount_column = quote_identifier(spec.amount_column);
    let table = quote_identifier(spec.table);
    let sql = format!(
        "SELECT COALESCE({month_expr}, '') AS month_key, \
                {account_expr} AS account_key, \
                COUNT(*) AS row_count, \
                COALESCE(SUM(ROUND({amount_column} * 100)), 0)::text AS cents \
         FROM {table} \
         GROUP BY 1, 2"
    );
    let rows = client.query(sql.as_str(), &[]).await.with_context(|| {
        format!(
            "agregar valores monetários da tabela de destino {} para verificação",
            spec.table
        )
    })?;
    let mut buckets = BTreeMap::new();
    for row in rows {
        let month: String = row.try_get(0)?;
        let account: String = row.try_get(1)?;
        let count: i64 = row.try_get(2)?;
        let cents_text: String = row.try_get(3)?;
        let count = u64::try_from(count).with_context(|| {
            format!(
                "contagem negativa na verificação monetária da tabela {}",
                spec.table
            )
        })?;
        let cents = parse_cents_text(&cents_text)?;
        buckets.insert(
            MoneyBucketKey { month, account },
            MoneyBucket { count, cents },
        );
    }
    Ok(buckets)
}

fn parse_cents_text(text: &str) -> Result<i128> {
    let trimmed = text.trim();
    if let Ok(value) = trimmed.parse::<i128>() {
        return Ok(value);
    }
    let decimal = crate::models::decimal_from_str(trimmed)?;
    let rounded = decimal.round_dp(0);
    decimal_integer(rounded, trimmed)
}

fn bucket_totals(buckets: &BTreeMap<MoneyBucketKey, MoneyBucket>) -> (u64, i128) {
    buckets
        .values()
        .fold((0_u64, 0_i128), |(count, cents), bucket| {
            (count + bucket.count, cents + bucket.cents)
        })
}

#[cfg(test)]
mod tests {
    use super::mask_connection_url;

    #[test]
    fn bigquery_import_verify_mask_hides_password_in_authority_and_query() {
        let masked = mask_connection_url(
            "postgres://user:synthetic-secret@db.example/phai?sslmode=require&password=query-secret",
        );
        assert!(!masked.contains("synthetic-secret"));
        assert!(!masked.contains("query-secret"));
        assert!(masked.contains("postgres://user:***@db.example/phai"));
        assert!(masked.contains("password=***"));
    }
}
