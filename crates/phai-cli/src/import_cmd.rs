use anyhow::{bail, Context, Result};
use clap::Args;
use phai_core::config::database_url_env_override;
use phai_core::import::bigquery::import_source;
use phai_core::import::mapping::{check_live_columns, TABLE_MAPPINGS};
use phai_core::import::source::{ImportSource, MemoryImportSource, SourceRow};
use phai_core::import::verify::{mask_connection_url, verify_source};
use phai_core::storage::bigquery::BigQueryStore;
use phai_core::AppConfig;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

/// Environment variable used by integration tests to feed a synthetic
/// in-memory source through the command without contacting BigQuery.
const SOURCE_FIXTURE_ENV: &str = "PHAI_IMPORT_SOURCE_FIXTURE";

#[derive(Args)]
pub struct ImportBigqueryArgs {
    /// Postgres target URL. Defaults to PHAI_DATABASE_URL when omitted.
    #[arg(long)]
    pub to: Option<String>,
    /// Only check the live BigQuery columns against the declared mapping.
    #[arg(long)]
    pub check: bool,
    /// Print the per-table plan and row counts without writing anything.
    #[arg(long)]
    pub dry_run: bool,
    /// Only verify the source against the target, without writing.
    #[arg(long)]
    pub verify_only: bool,
}

#[derive(Deserialize)]
struct SourceFixture {
    tables: BTreeMap<String, FixtureTable>,
}

#[derive(Deserialize)]
struct FixtureTable {
    columns: Vec<String>,
    #[serde(default)]
    rows: Vec<SourceRow>,
}

pub async fn run(args: ImportBigqueryArgs) -> Result<()> {
    let selected_modes = [args.check, args.dry_run, args.verify_only]
        .into_iter()
        .filter(|selected| *selected)
        .count();
    if selected_modes > 1 {
        bail!("--check, --dry-run e --verify-only são mutuamente exclusivos");
    }

    let target = resolve_target(&args);
    if !args.check && target.is_none() {
        bail!("informe o destino Postgres com --to ou PHAI_DATABASE_URL");
    }

    let (_, config) = crate::load_config().await?;
    let source = load_source(config).await?;

    if args.check {
        check_live_columns(source.as_ref()).await?;
        println!("check ok: colunas vivas da origem cobertas pelo mapeamento");
        return Ok(());
    }

    let target = target.expect("target validated above");

    if args.dry_run {
        return dry_run(source.as_ref(), &target).await;
    }

    if args.verify_only {
        let report = verify_source(source.as_ref(), &target).await?;
        print!("{}", report.render());
        report.ensure_clean()?;
        return Ok(());
    }

    let report = import_source(source.as_ref(), &target).await?;
    let mut inserted = 0;
    let mut updated = 0;
    let mut unchanged = 0;
    for table in &report.tables {
        inserted += table.inserted;
        updated += table.updated;
        unchanged += table.unchanged;
        println!(
            "imported table={} rows={} batches={} inserted={} updated={} unchanged={} target_only={}",
            table.table,
            table.rows,
            table.batches,
            table.inserted,
            table.updated,
            table.unchanged,
            table.target_only.len()
        );
        if !table.target_only.is_empty() {
            println!(
                "target_only table={} keys={}",
                table.table,
                table.target_only.join(",")
            );
        }
    }
    println!(
        "import total rows={} batches={} inserted={} updated={} unchanged={} target_only={}",
        report.rows, report.batches, inserted, updated, unchanged, report.target_only
    );
    print!("{}", report.verification.render());
    report.verification.ensure_clean()?;
    Ok(())
}

fn resolve_target(args: &ImportBigqueryArgs) -> Option<String> {
    args.to
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .or_else(database_url_env_override)
}

async fn load_source(config: AppConfig) -> Result<Box<dyn ImportSource>> {
    if let Some(path) = fixture_path() {
        let fixture = load_fixture(&path)?;
        return Ok(Box::new(fixture));
    }
    let store = BigQueryStore::new(config).await?;
    Ok(Box::new(store))
}

fn fixture_path() -> Option<PathBuf> {
    std::env::var_os(SOURCE_FIXTURE_ENV)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

fn load_fixture(path: &Path) -> Result<MemoryImportSource> {
    let raw = fs::read_to_string(path)
        .with_context(|| format!("falha ao ler fixture da origem: {}", path.display()))?;
    let fixture: SourceFixture = serde_json::from_str(&raw)
        .with_context(|| format!("fixture da origem inválida: {}", path.display()))?;
    let mut source = MemoryImportSource::new();
    for (table, entry) in fixture.tables {
        source.set_table_columns(&table, entry.columns);
        source.set_rows(&table, entry.rows);
    }
    Ok(source)
}

async fn dry_run(source: &dyn ImportSource, target: &str) -> Result<()> {
    check_live_columns(source).await?;
    let source_tables: BTreeSet<String> = source.tables().await?.into_iter().collect();
    let mappings: Vec<_> = TABLE_MAPPINGS
        .iter()
        .filter(|mapping| source_tables.contains(mapping.source_table))
        .filter(|mapping| {
            mapping
                .columns
                .iter()
                .any(|column| column.destination().is_some())
        })
        .collect();

    println!(
        "dry-run target={} tables={} (nenhuma escrita)",
        mask_connection_url(target),
        mappings.len()
    );
    let mut total_rows = 0;
    for mapping in mappings {
        let rows = source.rows(mapping.source_table).await?;
        let mapped = mapping
            .columns
            .iter()
            .filter(|column| column.destination().is_some())
            .count();
        let dropped = mapping.columns.len() - mapped;
        println!(
            "table={} rows={} columns={} dropped={}",
            mapping.source_table,
            rows.len(),
            mapped,
            dropped
        );
        total_rows += rows.len();
    }
    println!("dry-run total_rows={total_rows} nenhuma escrita");
    Ok(())
}
