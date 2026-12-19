//! BigQuery-to-Postgres table and row copy.
//!
//! The importer reads through the read-only [`ImportSource`] seam, checks the
//! source's live columns against the declared mapping, refuses a target whose
//! schema is not at the latest Postgres migration, and copies every mapped
//! table in foreign-key-safe order and every row in primary-key order, in
//! batches.
//!
//! Values cross the source seam as text so money is never routed through a
//! float. Decimal money strings and integer-cent columns are converted to
//! exact decimal strings before reaching Postgres `NUMERIC`.

use super::mapping::{check_live_columns, ColumnMapping, TableMapping, TABLE_MAPPINGS};
use super::source::ImportSource;
use anyhow::{anyhow, bail, Context, Result};
use rust_decimal::Decimal;
use std::collections::{BTreeMap, BTreeSet};
use tokio_postgres::types::ToSql;
use tokio_postgres::Client;

/// Latest Postgres migration version the target must already be at.
pub const LATEST_SCHEMA_VERSION: &str = "045_receipt_items";

/// Default rows per insert batch.
pub const DEFAULT_BATCH_SIZE: usize = 500;

/// Result of copying one table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableImportReport {
    pub table: String,
    pub rows: usize,
    pub batches: usize,
}

/// Result of an import run, in foreign-key-safe table order.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ImportReport {
    pub tables: Vec<TableImportReport>,
    pub rows: usize,
    pub batches: usize,
}

/// Copy every mapped table from `source` into the Postgres database at
/// `target_url`.
pub async fn import_source<S: ImportSource + ?Sized>(
    source: &S,
    target_url: &str,
) -> Result<ImportReport> {
    import_source_with_batch_size(source, target_url, DEFAULT_BATCH_SIZE).await
}

/// Copy every mapped table from `source` into the Postgres database at
/// `target_url`, inserting `batch_size` rows per transaction.
pub async fn import_source_with_batch_size<S: ImportSource + ?Sized>(
    source: &S,
    target_url: &str,
    batch_size: usize,
) -> Result<ImportReport> {
    if batch_size == 0 {
        bail!("tamanho de lote da importação deve ser maior que zero");
    }
    check_live_columns(source).await?;
    let (mut client, connection_task) = connect_target(target_url).await?;
    let result = import_with_client(source, &mut client, batch_size).await;
    connection_task.abort();
    let _ = connection_task.await;
    result
}

async fn import_with_client<S: ImportSource + ?Sized>(
    source: &S,
    client: &mut Client,
    batch_size: usize,
) -> Result<ImportReport> {
    ensure_latest_schema_version(client).await?;
    let source_tables: BTreeSet<String> = source.tables().await?.into_iter().collect();
    let mut report = ImportReport::default();
    for mapping in TABLE_MAPPINGS {
        if !source_tables.contains(mapping.source_table) {
            continue;
        }
        let table_report = copy_table(source, client, mapping, batch_size).await?;
        report.rows += table_report.rows;
        report.batches += table_report.batches;
        report.tables.push(table_report);
    }
    Ok(report)
}

/// Refuse a target that is not at [`LATEST_SCHEMA_VERSION`].
pub async fn ensure_latest_schema_version(client: &Client) -> Result<()> {
    let rows = client
        .query(
            "SELECT version FROM schema_versions ORDER BY version DESC LIMIT 1",
            &[],
        )
        .await
        .with_context(|| {
            format!(
                "recusando importação: não foi possível ler schema_versions do destino \
                 (versão mais recente esperada: {LATEST_SCHEMA_VERSION})"
            )
        })?;
    let Some(row) = rows.first() else {
        bail!(
            "recusando importação: schema de destino sem versões registradas \
             (versão mais recente esperada: {LATEST_SCHEMA_VERSION})"
        );
    };
    let found: String = row.try_get(0)?;
    if found != LATEST_SCHEMA_VERSION {
        bail!(
            "recusando importação: schema de destino não está na versão mais recente: \
             esperada {LATEST_SCHEMA_VERSION}, encontrada {found}"
        );
    }
    Ok(())
}

async fn copy_table<S: ImportSource + ?Sized>(
    source: &S,
    client: &mut Client,
    mapping: &TableMapping,
    batch_size: usize,
) -> Result<TableImportReport> {
    let mapped_columns: Vec<&ColumnMapping> = mapping
        .columns
        .iter()
        .filter(|column| column.destination().is_some())
        .collect();
    if mapped_columns.is_empty() {
        return Ok(TableImportReport {
            table: mapping.source_table.to_string(),
            rows: 0,
            batches: 0,
        });
    }

    let target_types = target_column_types(client, mapping.target_table).await?;
    let mut plan: Vec<(&ColumnMapping, &'static str, &'static str)> =
        Vec::with_capacity(mapped_columns.len());
    for column in mapped_columns {
        let destination = column
            .destination()
            .expect("mapped column always has a destination");
        let cast_type = target_types.get(destination).copied().with_context(|| {
            format!(
                "coluna de destino ausente na tabela {}: {}",
                mapping.target_table, destination
            )
        })?;
        plan.push((column, destination, cast_type));
    }

    let mut rows = source.rows(mapping.source_table).await?;
    rows.sort_by(|left, right| {
        source_primary_key(left, mapping.primary_key)
            .cmp(source_primary_key(right, mapping.primary_key))
    });
    if rows.is_empty() {
        return Ok(TableImportReport {
            table: mapping.source_table.to_string(),
            rows: 0,
            batches: 0,
        });
    }

    let sql = insert_sql(mapping, &plan);
    let statement = client
        .prepare(&sql)
        .await
        .with_context(|| format!("preparar INSERT da tabela {}", mapping.target_table))?;

    let mut batches = 0;
    for chunk in rows.chunks(batch_size) {
        let tx = client
            .transaction()
            .await
            .with_context(|| format!("iniciar transação da tabela {}", mapping.target_table))?;
        for row in chunk {
            let mut values: Vec<Option<String>> = Vec::with_capacity(plan.len());
            for (column, destination, cast_type) in &plan {
                let raw = row
                    .get(column.source_column)
                    .and_then(|value| value.as_deref());
                let value = match raw {
                    None => None,
                    Some(text) => Some(normalize_value(
                        column.source_column,
                        destination,
                        cast_type,
                        text,
                    )?),
                };
                values.push(value);
            }
            let params: Vec<&(dyn ToSql + Sync)> = values
                .iter()
                .map(|value| value as &(dyn ToSql + Sync))
                .collect();
            tx.execute(&statement, &params).await.with_context(|| {
                format!(
                    "importar linha da tabela {} (chave {}={})",
                    mapping.target_table,
                    mapping.primary_key,
                    source_primary_key(row, mapping.primary_key)
                )
            })?;
        }
        tx.commit()
            .await
            .with_context(|| format!("confirmar lote da tabela {}", mapping.target_table))?;
        batches += 1;
    }

    Ok(TableImportReport {
        table: mapping.source_table.to_string(),
        rows: rows.len(),
        batches,
    })
}

fn insert_sql(
    mapping: &TableMapping,
    plan: &[(&ColumnMapping, &'static str, &'static str)],
) -> String {
    let columns = plan
        .iter()
        .map(|(_, destination, _)| quote_identifier(destination))
        .collect::<Vec<_>>()
        .join(", ");
    let placeholders = plan
        .iter()
        .enumerate()
        .map(|(index, (_, _, cast_type))| format!("(${}::text)::{}", index + 1, cast_type))
        .collect::<Vec<_>>()
        .join(", ");
    let updates = plan
        .iter()
        .filter(|(_, destination, _)| *destination != mapping.primary_key)
        .map(|(_, destination, _)| {
            let quoted = quote_identifier(destination);
            format!("{quoted} = EXCLUDED.{quoted}")
        })
        .collect::<Vec<_>>()
        .join(", ");
    let conflict = if updates.is_empty() {
        "DO NOTHING".to_string()
    } else {
        format!("DO UPDATE SET {updates}")
    };
    format!(
        "INSERT INTO {} ({columns}) VALUES ({placeholders}) \
         ON CONFLICT ({}) {conflict}",
        quote_identifier(mapping.target_table),
        quote_identifier(mapping.primary_key),
    )
}

async fn target_column_types(
    client: &Client,
    table: &str,
) -> Result<BTreeMap<String, &'static str>> {
    let rows = client
        .query(
            "
            SELECT column_name, data_type
            FROM information_schema.columns
            WHERE table_schema = current_schema()
              AND table_name = $1
            ",
            &[&table],
        )
        .await
        .with_context(|| format!("ler colunas de destino da tabela {table}"))?;
    let mut types = BTreeMap::new();
    for row in rows {
        let name: String = row.try_get(0)?;
        let data_type: String = row.try_get(1)?;
        let cast_type = postgres_cast_type(&data_type)?;
        types.insert(name, cast_type);
    }
    if types.is_empty() {
        bail!("tabela de destino ausente: {table}");
    }
    Ok(types)
}

fn postgres_cast_type(data_type: &str) -> Result<&'static str> {
    match data_type {
        "text" | "character varying" => Ok("text"),
        "jsonb" | "json" => Ok("jsonb"),
        "timestamp with time zone" => Ok("timestamptz"),
        "timestamp without time zone" => Ok("timestamp"),
        "date" => Ok("date"),
        "numeric" => Ok("numeric"),
        "bigint" => Ok("bigint"),
        "integer" => Ok("integer"),
        "smallint" => Ok("smallint"),
        "double precision" => Ok("double precision"),
        "real" => Ok("real"),
        "boolean" => Ok("boolean"),
        other => bail!("tipo Postgres não suportado pela importação: {other}"),
    }
}

fn normalize_value(
    source_column: &str,
    destination_column: &str,
    cast_type: &str,
    value: &str,
) -> Result<String> {
    if cast_type == "numeric" && is_money_column(destination_column) {
        let trimmed = value.trim();
        if source_column.ends_with("_cents") {
            let cents: i64 = trimmed
                .parse()
                .with_context(|| format!("cents inválidos em {source_column}: {value}"))?;
            return Ok(Decimal::new(cents, 2).to_string());
        }
        let decimal = crate::models::decimal_from_str(trimmed)?;
        return Ok(decimal.to_string());
    }
    Ok(value.to_string())
}

fn is_money_column(column: &str) -> bool {
    matches!(
        column,
        "amount"
            | "balance"
            | "credit_limit"
            | "amount_lower"
            | "amount_upper"
            | "min_abs_amount"
            | "unit_price"
            | "total_price"
    )
}

fn source_primary_key<'a>(row: &'a super::source::SourceRow, column: &str) -> &'a str {
    row.get(column)
        .and_then(|value| value.as_deref())
        .unwrap_or("")
}

fn quote_identifier(identifier: &str) -> String {
    format!("\"{}\"", identifier.replace('"', "\"\""))
}

fn url_requests_tls(database_url: &str) -> bool {
    let query = database_url
        .split_once('?')
        .map(|(_, query)| query)
        .unwrap_or("");
    query.split('&').any(|pair| {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        key.eq_ignore_ascii_case("sslmode") && value.eq_ignore_ascii_case("require")
    })
}

async fn connect_target(database_url: &str) -> Result<(Client, tokio::task::JoinHandle<()>)> {
    if url_requests_tls(database_url) {
        let mut pg_config: tokio_postgres::Config = database_url
            .parse()
            .map_err(|_| anyhow!("URL de conexão Postgres inválida"))?;
        pg_config.ssl_mode(tokio_postgres::config::SslMode::Require);
        let mut roots = rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let rustls_config = rustls::ClientConfig::builder()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let connector = tokio_postgres_rustls::MakeRustlsConnect::new(rustls_config);
        let (client, connection) = pg_config
            .connect(connector)
            .await
            .context("Falha ao conectar no Postgres de destino")?;
        let connection_task = tokio::spawn(async move {
            let _ = connection.await;
        });
        return Ok((client, connection_task));
    }

    let (client, connection) = tokio_postgres::connect(database_url, tokio_postgres::NoTls)
        .await
        .context("Falha ao conectar no Postgres de destino")?;
    let connection_task = tokio::spawn(async move {
        let _ = connection.await;
    });
    Ok((client, connection_task))
}

#[cfg(test)]
mod tests {
    use super::normalize_value;

    #[test]
    fn bigquery_import_money_accepts_decimal_string_and_integer_cents() {
        assert_eq!(
            normalize_value("amount", "amount", "numeric", "123.4500").unwrap(),
            "123.4500"
        );
        assert_eq!(
            normalize_value("amount", "amount", "numeric", "1234567890123456.78").unwrap(),
            "1234567890123456.78"
        );
        assert_eq!(
            normalize_value("amount_cents", "amount", "numeric", "-12345").unwrap(),
            "-123.45"
        );
    }
}
