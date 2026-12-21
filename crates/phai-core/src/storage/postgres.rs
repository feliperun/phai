use super::{validate_table_name, FinanceStore, TransactionAnatomyPatch};
use crate::enrichment::types::CnpjInfo;
use crate::models::{
    AccountRecord, AccountSnapshotRecord, AuditEvent, BudgetStatusRow, CardClosedTransactionRow,
    CardSummaryRow, CashflowRow, CategoryBudgetRecord, CategoryRecord, CheckingBalance,
    DailyPulseItem, DuplicateTransactionGroup, ForecastRecord, ForecastTemplateRecord,
    ForecastVsActualRow, MonthlySpendRow, PlanChangeRecord, PlanScenarioRecord, RuleRecord,
    TransactionContextRow, TransactionRecord, UncategorizedRow,
};
use crate::splits::{
    ItemPriceRow, ReceiptItemRecord, SplitCandidateRow, TransactionSplitDetail,
    TransactionSplitLineRecord, TransactionSplitRecord,
};
use anyhow::{anyhow, Context, Result};
use async_trait::async_trait;
use chrono::{Datelike, Days, Duration, NaiveDate, Utc};
use deadpool_postgres::{Manager, Pool};
use rust_decimal::prelude::ToPrimitive;
use rust_decimal::Decimal;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use tokio_postgres::types::ToSql;
use tokio_postgres::{NoTls, Row};
use tokio_postgres_rustls::MakeRustlsConnect;

/// PostgreSQL-backed [`FinanceStore`].
pub struct PostgresStore {
    pool: Pool,
}

impl PostgresStore {
    /// Build a connection pool for `database_url`.
    ///
    /// A URL carrying `sslmode=require` uses TLS backed by `rustls` and the
    /// `webpki-roots` trust store; every other URL connects in plain text.
    pub fn new(database_url: &str) -> Result<Self> {
        let tls = url_requests_tls(database_url);
        let mut pg_config: tokio_postgres::Config = database_url
            .parse()
            .map_err(|_| anyhow!("URL de conexão Postgres inválida"))?;
        if tls {
            pg_config.ssl_mode(tokio_postgres::config::SslMode::Require);
        } else {
            pg_config.ssl_mode(tokio_postgres::config::SslMode::Disable);
        }

        let manager = if tls {
            let mut roots = rustls::RootCertStore::empty();
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            let rustls_config = rustls::ClientConfig::builder()
                .with_root_certificates(roots)
                .with_no_client_auth();
            Manager::new(pg_config, MakeRustlsConnect::new(rustls_config))
        } else {
            Manager::new(pg_config, NoTls)
        };

        let pool = Pool::builder(manager)
            .max_size(16)
            .build()
            .context("Falha ao criar pool de conexões Postgres")?;
        Ok(Self { pool })
    }

    /// Alias for [`Self::new`].
    pub fn from_url(database_url: &str) -> Result<Self> {
        Self::new(database_url)
    }

    async fn client(&self) -> Result<deadpool_postgres::Client> {
        self.pool
            .get()
            .await
            .context("Falha ao obter conexão Postgres")
    }

    async fn resolve_split_line_target(&self, transaction_id: &str) -> Result<Option<String>> {
        let client = self.client().await?;
        let row = client
            .query_opt(
                "
                SELECT parent_transaction_id
                FROM transaction_split_lines
                WHERE split_line_id = $1
                  AND status IN ('active', 'confirmed')
                LIMIT 1
                ",
                &[&transaction_id],
            )
            .await?;
        Ok(row.map(|row| row.try_get::<_, String>(0)).transpose()?)
    }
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

async fn table_exists(client: &tokio_postgres::Client, table: &str) -> Result<bool> {
    let row = client
        .query_opt(
            "
            SELECT 1
            FROM information_schema.tables
            WHERE table_schema = current_schema()
              AND table_name = $1
            LIMIT 1
            ",
            &[&table],
        )
        .await?;
    Ok(row.is_some())
}

fn transaction_record_from_row(row: &Row) -> Result<TransactionRecord> {
    let raw_description: String = row.try_get(3)?;
    let description: Option<String> = row.try_get(4)?;
    Ok(TransactionRecord {
        transaction_id: row.try_get(0)?,
        account_id: row.try_get(1)?,
        transaction_date: row.try_get(2)?,
        raw_description: if raw_description.trim().is_empty() {
            description.clone().unwrap_or_default()
        } else {
            raw_description
        },
        description,
        merchant_name: row.try_get(5)?,
        purpose: row.try_get(6)?,
        amount: row.try_get(7)?,
        tx_type: row.try_get(8)?,
        category_id: row.try_get(9)?,
        category_source: row.try_get(10)?,
        context: row.try_get(11)?,
        classifier_trace: row.try_get(12)?,
        payment_status: row.try_get(13)?,
        source: row.try_get(14)?,
        actor_id: row.try_get(15)?,
        idempotency_key: row.try_get(16)?,
        metadata_json: row.try_get(17)?,
        created_at: row.try_get(18)?,
        updated_at: row.try_get(19)?,
        enrichment_attempted_at: row.try_get(20)?,
        amount_cents: None,
    })
}

fn rule_record_from_row(row: &Row) -> Result<RuleRecord> {
    Ok(RuleRecord {
        rule_id: row.try_get(0)?,
        body: row.try_get(1)?,
        status: row.try_get(2)?,
        actor_id: row.try_get(3)?,
        idempotency_key: row.try_get(4)?,
        created_at: row.try_get(5)?,
        updated_at: row.try_get(6)?,
    })
}

fn category_record_from_row(row: &Row) -> Result<CategoryRecord> {
    let metadata_json: Value = row.try_get(3)?;
    Ok(CategoryRecord {
        category_id: row.try_get(0)?,
        name: row.try_get(1)?,
        parent_category_id: row.try_get(2)?,
        metadata_json,
        actor_id: row.try_get(4)?,
        updated_at: row.try_get(5)?,
    })
}

fn category_budget_record_from_row(row: &Row) -> Result<CategoryBudgetRecord> {
    let threshold: i32 = row.try_get(5)?;
    let amount: Decimal = row.try_get(4)?;
    Ok(CategoryBudgetRecord {
        budget_id: row.try_get(0)?,
        category_id: row.try_get(1)?,
        subcategory_id: row.try_get(2)?,
        month_ref: row.try_get(3)?,
        amount,
        alert_threshold_pct: i64::from(threshold),
        actor_id: row.try_get(6)?,
        idempotency_key: row.try_get(7)?,
        created_at: row.try_get(8)?,
        updated_at: row.try_get(9)?,
    })
}

/// A month-specific budget wins over the default budget (`month_ref` NULL) for the same
/// category and subcategory.
fn effective_budgets(
    records: Vec<CategoryBudgetRecord>,
) -> BTreeMap<(String, Option<String>), CategoryBudgetRecord> {
    let mut effective = BTreeMap::new();
    for record in records {
        let key = (record.category_id.clone(), record.subcategory_id.clone());
        match effective.entry(key) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(record);
            }
            std::collections::btree_map::Entry::Occupied(mut entry) => {
                if record.month_ref.is_some() {
                    entry.insert(record);
                }
            }
        }
    }
    effective
}

/// `(day_of_month, days_in_month)` when `month` is the month of `today`, used to project
/// the month's spend; `None` for any other month.
fn month_progress(month: &str, today: NaiveDate) -> Option<(u32, u32)> {
    if month != today.format("%Y-%m").to_string() {
        return None;
    }
    let first_next = if today.month() == 12 {
        NaiveDate::from_ymd_opt(today.year() + 1, 1, 1)
    } else {
        NaiveDate::from_ymd_opt(today.year(), today.month() + 1, 1)
    }
    .unwrap_or(today);
    let last = first_next.checked_sub_days(Days::new(1)).unwrap_or(today);
    Some((today.day(), last.day()))
}

fn percent_of(amount: Decimal, budget: Decimal) -> Decimal {
    if budget.is_zero() {
        Decimal::ZERO
    } else {
        (amount / budget * Decimal::from(100)).round_dp(2)
    }
}

fn budget_status_row(
    month: &str,
    category_id: String,
    record: CategoryBudgetRecord,
    actual: Decimal,
    progress: Option<(u32, u32)>,
) -> BudgetStatusRow {
    let budget = record.amount;
    let usage_pct = percent_of(actual, budget);
    let projected_pct = match progress {
        Some((day_of_month, days_in_month)) if day_of_month > 0 => percent_of(
            actual / Decimal::from(day_of_month) * Decimal::from(days_in_month),
            budget,
        ),
        _ => usage_pct,
    };
    BudgetStatusRow {
        category_id,
        subcategory_id: record.subcategory_id,
        month_ref: month.to_string(),
        budget_amount: budget,
        actual_amount: actual,
        usage_pct,
        projected_pct,
        alert: usage_pct >= Decimal::from(record.alert_threshold_pct),
        alert_threshold_pct: record.alert_threshold_pct,
    }
}

fn forecast_record_from_row(row: &Row) -> Result<ForecastRecord> {
    Ok(ForecastRecord {
        forecast_id: row.try_get(0)?,
        due_date: row.try_get(1)?,
        description: row.try_get(2)?,
        amount: row.try_get(3)?,
        category_id: row.try_get(4)?,
        account_id: row.try_get(5)?,
        status: row.try_get(6)?,
        recurrence: row.try_get(7)?,
        actor_id: row.try_get(8)?,
        idempotency_key: row.try_get(9)?,
        metadata_json: row.try_get(10)?,
        created_at: row.try_get(11)?,
        updated_at: row.try_get(12)?,
        template_id: row.try_get(13)?,
        realized_transaction_id: row.try_get(14)?,
        realized_at: row.try_get(15)?,
    })
}

fn forecast_template_record_from_row(row: &Row) -> Result<ForecastTemplateRecord> {
    Ok(ForecastTemplateRecord {
        template_id: row.try_get(0)?,
        kind: row.try_get(1)?,
        description: row.try_get(2)?,
        merchant_pattern: row.try_get(3)?,
        category_id: row.try_get(4)?,
        account_id: row.try_get(5)?,
        amount: row.try_get(6)?,
        amount_lower: row.try_get(7)?,
        amount_upper: row.try_get(8)?,
        cadence: row.try_get(9)?,
        next_due_day: row.try_get(10)?,
        start_date: row.try_get(11)?,
        end_date: row.try_get(12)?,
        remaining_count: row.try_get(13)?,
        source: row.try_get(14)?,
        confidence: row.try_get(15)?,
        status: row.try_get(16)?,
        metadata_json: row.try_get(17)?,
        actor_id: row.try_get(18)?,
        idempotency_key: row.try_get(19)?,
        created_at: row.try_get(20)?,
        updated_at: row.try_get(21)?,
    })
}

fn plan_scenario_record_from_row(row: &Row) -> Result<PlanScenarioRecord> {
    Ok(PlanScenarioRecord {
        scenario_id: row.try_get(0)?,
        name: row.try_get(1)?,
        description: row.try_get(2)?,
        status: row.try_get(3)?,
        promoted_at: row.try_get(4)?,
        metadata_json: row.try_get(5)?,
        actor_id: row.try_get(6)?,
        idempotency_key: row.try_get(7)?,
        created_at: row.try_get(8)?,
        updated_at: row.try_get(9)?,
    })
}

fn plan_change_record_from_row(row: &Row) -> Result<PlanChangeRecord> {
    Ok(PlanChangeRecord {
        change_id: row.try_get(0)?,
        scenario_id: row.try_get(1)?,
        kind: row.try_get(2)?,
        target_forecast_id: row.try_get(3)?,
        target_template_id: row.try_get(4)?,
        month: row.try_get(5)?,
        effective_from: row.try_get(6)?,
        amount: row.try_get(7)?,
        months_count: row.try_get(8)?,
        description: row.try_get(9)?,
        category_id: row.try_get(10)?,
        account_id: row.try_get(11)?,
        status: row.try_get(12)?,
        payload_json: row.try_get(13)?,
        actor_id: row.try_get(14)?,
        idempotency_key: row.try_get(15)?,
        created_at: row.try_get(16)?,
        updated_at: row.try_get(17)?,
    })
}

fn split_record_from_row(row: &Row) -> Result<TransactionSplitRecord> {
    Ok(TransactionSplitRecord {
        split_id: row.try_get(0)?,
        parent_transaction_id: row.try_get(1)?,
        payload_hash: row.try_get(2)?,
        status: row.try_get(3)?,
        source: row.try_get(4)?,
        notes: row.try_get(5)?,
        actor_id: row.try_get(6)?,
        idempotency_key: row.try_get(7)?,
        created_at: row.try_get(8)?,
        updated_at: row.try_get(9)?,
        metadata_json: row.try_get(10)?,
    })
}

fn split_line_record_from_row(row: &Row) -> Result<TransactionSplitLineRecord> {
    Ok(TransactionSplitLineRecord {
        split_line_id: row.try_get(0)?,
        split_id: row.try_get(1)?,
        parent_transaction_id: row.try_get(2)?,
        line_index: row.try_get(3)?,
        description: row.try_get(4)?,
        amount: row.try_get(5)?,
        category_id: row.try_get(6)?,
        category_source: row.try_get(7)?,
        context: row.try_get(8)?,
        status: row.try_get(9)?,
        actor_id: row.try_get(10)?,
        idempotency_key: row.try_get(11)?,
        metadata_json: row.try_get(12)?,
        created_at: row.try_get(13)?,
        updated_at: row.try_get(14)?,
    })
}

fn receipt_item_record_from_row(row: &Row) -> Result<ReceiptItemRecord> {
    Ok(ReceiptItemRecord {
        receipt_item_id: row.try_get(0)?,
        parent_transaction_id: row.try_get(1)?,
        split_id: row.try_get(2)?,
        split_line_id: row.try_get(3)?,
        item_index: row.try_get(4)?,
        description: row.try_get(5)?,
        quantity: row.try_get(6)?,
        unit: row.try_get(7)?,
        unit_price: row.try_get(8)?,
        total_price: row.try_get(9)?,
        code: row.try_get(10)?,
        store_name: row.try_get(11)?,
        status: row.try_get(12)?,
        actor_id: row.try_get(13)?,
        idempotency_key: row.try_get(14)?,
        created_at: row.try_get(15)?,
        updated_at: row.try_get(16)?,
        metadata_json: row.try_get(17)?,
    })
}

fn card_summary_row_from_row(row: Row) -> Result<CardSummaryRow> {
    let total_charges: Decimal = row.try_get(2)?;
    let open_amount: Decimal = row.try_get(3)?;
    let installments_future: Decimal = row.try_get(4)?;
    Ok(CardSummaryRow {
        month_ref: row.try_get(0)?,
        account_id: row.try_get(1)?,
        total_charges: sqlite_real_decimal(total_charges),
        open_amount: sqlite_real_decimal(open_amount),
        installments_future: sqlite_real_decimal(installments_future),
        transaction_count: row.try_get(5)?,
    })
}

/// Render a rounded monetary aggregate the way SQLite's
/// `CAST(ROUND(...) AS TEXT)` renders a REAL value: up to two decimal places
/// with trailing zeros stripped, but always at least one decimal digit
/// (`150.0`, `152.3`, `0.0`). Postgres NUMERIC keeps a fixed scale instead,
/// so normalise it here to keep report output byte-identical across backends.
fn sqlite_real_decimal(value: Decimal) -> Decimal {
    let mut normalized = value.round_dp(2).normalize();
    if normalized.scale() == 0 {
        normalized.rescale(1);
    }
    normalized
}

fn decimal_to_cents(value: Decimal) -> Result<i64> {
    let scaled = (value * Decimal::from(100u32)).round();
    scaled
        .to_i64()
        .with_context(|| format!("Valor monetário fora do range i64: {value}"))
}

fn last_day_of_target_month(month_start: NaiveDate, today: NaiveDate) -> Result<NaiveDate> {
    let (year, month) = (month_start.year(), month_start.month());
    let next_month_first = if month == 12 {
        NaiveDate::from_ymd_opt(year + 1, 1, 1)
    } else {
        NaiveDate::from_ymd_opt(year, month + 1, 1)
    }
    .context("Falha ao calcular início do mês seguinte")?;
    let last_day = next_month_first
        .checked_sub_days(Days::new(1))
        .context("Falha ao calcular último dia do mês")?;
    Ok(if last_day > today { today } else { last_day })
}

#[async_trait(?Send)]
impl FinanceStore for PostgresStore {
    async fn applied_migrations(&self) -> Result<BTreeSet<String>> {
        let client = self.client().await?;
        if !table_exists(&client, "schema_versions").await? {
            return Ok(BTreeSet::new());
        }
        let rows = client
            .query("SELECT version FROM schema_versions ORDER BY version", &[])
            .await?;
        let mut versions = BTreeSet::new();
        for row in rows {
            versions.insert(row.try_get::<_, String>(0)?);
        }
        Ok(versions)
    }

    async fn apply_sql(&self, sql: &str) -> Result<()> {
        let client = self.client().await?;
        client
            .batch_execute(sql)
            .await
            .context("Falha ao aplicar SQL")?;
        Ok(())
    }

    async fn record_migration(&self, version: &str) -> Result<()> {
        let client = self.client().await?;
        client
            .execute(
                "
                INSERT INTO schema_versions (version, applied_at)
                VALUES ($1, $2)
                ON CONFLICT (version) DO UPDATE SET applied_at = EXCLUDED.applied_at
                ",
                &[&version, &Utc::now()],
            )
            .await?;
        Ok(())
    }

    async fn read_cnpj_cache(&self, cnpj: &str) -> Result<Option<Option<CnpjInfo>>> {
        let client = self.client().await?;
        let row = client
            .query_opt(
                "
                SELECT found, data_json, fetched_at
                FROM cnpj_cache
                WHERE cnpj = $1
                ",
                &[&cnpj],
            )
            .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let found: bool = row.try_get(0)?;
        let data_json: Option<Value> = row.try_get(1)?;
        let fetched_at: chrono::DateTime<Utc> = row.try_get(2)?;
        if Utc::now() - fetched_at > Duration::days(30) {
            return Ok(None);
        }
        if !found {
            return Ok(Some(None));
        }
        let data = data_json.context("cnpj_cache linha com found=true sem data_json")?;
        let info: CnpjInfo =
            serde_json::from_value(data).context("Falha ao parsear cnpj_cache.data_json")?;
        Ok(Some(Some(info)))
    }

    async fn write_cnpj_cache(&self, cnpj: &str, info: Option<&CnpjInfo>) -> Result<()> {
        let (found, data_json) = match info {
            Some(value) => (
                true,
                Some(serde_json::to_value(value).context("Falha ao serializar CnpjInfo")?),
            ),
            None => (false, None),
        };
        let fetched_at = Utc::now();
        let client = self.client().await?;
        client
            .execute(
                "
                INSERT INTO cnpj_cache (cnpj, found, data_json, fetched_at)
                VALUES ($1, $2, $3, $4)
                ON CONFLICT (cnpj) DO UPDATE SET
                    found = EXCLUDED.found,
                    data_json = EXCLUDED.data_json,
                    fetched_at = EXCLUDED.fetched_at
                ",
                &[&cnpj, &found, &data_json, &fetched_at],
            )
            .await
            .context("Falha ao gravar cnpj_cache")?;
        Ok(())
    }

    async fn upsert_accounts(&self, rows: &[AccountRecord]) -> Result<usize> {
        if rows.is_empty() {
            return Ok(0);
        }
        let mut client = self.client().await?;
        let tx = client.transaction().await?;
        let stmt = tx
            .prepare(
                "
                INSERT INTO accounts (
                  account_id, owner, account_type, bank, label, pluggy_account_id, pluggy_item_id,
                  status, actor_id, idempotency_key, metadata_json, created_at, updated_at
                ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)
                ON CONFLICT (account_id) DO UPDATE SET
                  owner = EXCLUDED.owner,
                  account_type = EXCLUDED.account_type,
                  bank = EXCLUDED.bank,
                  label = EXCLUDED.label,
                  pluggy_account_id = EXCLUDED.pluggy_account_id,
                  pluggy_item_id = EXCLUDED.pluggy_item_id,
                  status = EXCLUDED.status,
                  actor_id = EXCLUDED.actor_id,
                  idempotency_key = EXCLUDED.idempotency_key,
                  metadata_json = EXCLUDED.metadata_json,
                  updated_at = EXCLUDED.updated_at
                ",
            )
            .await?;
        for row in rows {
            tx.execute(
                &stmt,
                &[
                    &row.account_id,
                    &row.owner,
                    &row.account_type,
                    &row.bank,
                    &row.label,
                    &row.pluggy_account_id,
                    &row.pluggy_item_id,
                    &row.status,
                    &row.actor_id,
                    &row.idempotency_key,
                    &row.metadata_json,
                    &row.created_at,
                    &row.updated_at,
                ],
            )
            .await?;
        }
        drop(stmt);
        tx.commit().await?;
        Ok(rows.len())
    }

    async fn get_accounts(&self) -> Result<Vec<AccountRecord>> {
        let client = self.client().await?;
        let rows = client
            .query(
                "
                SELECT
                  account_id, owner, account_type, bank, label,
                  pluggy_account_id, pluggy_item_id, status, actor_id, idempotency_key,
                  metadata_json, created_at, updated_at
                FROM accounts
                ORDER BY account_id
                ",
                &[],
            )
            .await?;
        rows.into_iter()
            .map(|row| {
                let metadata_json: Value = row.try_get(10)?;
                Ok(AccountRecord {
                    account_id: row.try_get(0)?,
                    owner: row.try_get(1)?,
                    account_type: row.try_get(2)?,
                    bank: row.try_get(3)?,
                    label: row.try_get(4)?,
                    pluggy_account_id: row.try_get(5)?,
                    pluggy_item_id: row.try_get(6)?,
                    status: row.try_get(7)?,
                    actor_id: row.try_get(8)?,
                    idempotency_key: row.try_get(9)?,
                    metadata_json,
                    created_at: row.try_get(11)?,
                    updated_at: row.try_get(12)?,
                })
            })
            .collect()
    }

    async fn insert_account_snapshots(&self, rows: &[AccountSnapshotRecord]) -> Result<usize> {
        if rows.is_empty() {
            return Ok(0);
        }
        let mut client = self.client().await?;
        let tx = client.transaction().await?;
        let stmt = tx
            .prepare(
                "
                INSERT INTO account_snapshots (
                  snapshot_id, account_id, snapshot_date, balance, credit_limit, currency_code,
                  source, actor_id, idempotency_key, metadata_json, created_at
                ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
                ON CONFLICT DO NOTHING
                ",
            )
            .await?;
        for row in rows {
            tx.execute(
                &stmt,
                &[
                    &row.snapshot_id,
                    &row.account_id,
                    &row.snapshot_date,
                    &row.balance,
                    &row.credit_limit,
                    &row.currency_code,
                    &row.source,
                    &row.actor_id,
                    &row.idempotency_key,
                    &row.metadata_json,
                    &row.created_at,
                ],
            )
            .await?;
        }
        drop(stmt);
        tx.commit().await?;
        Ok(rows.len())
    }

    async fn latest_account_snapshots(&self) -> Result<Vec<AccountSnapshotRecord>> {
        let client = self.client().await?;
        let rows = client
            .query(
                "
                SELECT DISTINCT ON (account_id)
                  snapshot_id, account_id, snapshot_date, balance, credit_limit,
                  currency_code, source, actor_id, idempotency_key, metadata_json,
                  created_at
                FROM account_snapshots
                ORDER BY account_id, snapshot_date DESC, created_at DESC
                ",
                &[],
            )
            .await?;
        rows.into_iter()
            .map(|row| {
                let metadata_json: Value = row.try_get(9)?;
                Ok(AccountSnapshotRecord {
                    snapshot_id: row.try_get(0)?,
                    account_id: row.try_get(1)?,
                    snapshot_date: row.try_get(2)?,
                    balance: row.try_get(3)?,
                    credit_limit: row.try_get(4)?,
                    currency_code: row.try_get(5)?,
                    source: row.try_get(6)?,
                    actor_id: row.try_get(7)?,
                    idempotency_key: row.try_get(8)?,
                    metadata_json,
                    created_at: row.try_get(10)?,
                })
            })
            .collect()
    }

    async fn upsert_transactions(&self, rows: &[TransactionRecord]) -> Result<usize> {
        if rows.is_empty() {
            return Ok(0);
        }
        let mut client = self.client().await?;
        let tx = client.transaction().await?;
        let stmt = tx
            .prepare(
                "
                INSERT INTO transactions (
                  transaction_id, account_id, transaction_date, raw_description, description,
                  merchant_name, purpose, amount, tx_type, category_id, category_source, context,
                  classifier_trace, payment_status, source, actor_id, idempotency_key, metadata_json,
                  created_at, updated_at, enrichment_attempted_at
                ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20, $21)
                ON CONFLICT (transaction_id) DO UPDATE SET
                  account_id = EXCLUDED.account_id,
                  transaction_date = EXCLUDED.transaction_date,
                  raw_description = COALESCE(NULLIF(transactions.raw_description, ''), EXCLUDED.raw_description),
                  description = CASE
                    WHEN EXCLUDED.source = 'pluggy' THEN COALESCE(transactions.description, EXCLUDED.description)
                    ELSE EXCLUDED.description
                  END,
                  merchant_name = COALESCE(transactions.merchant_name, EXCLUDED.merchant_name),
                  purpose = COALESCE(transactions.purpose, EXCLUDED.purpose),
                  amount = EXCLUDED.amount,
                  tx_type = EXCLUDED.tx_type,
                  category_id = CASE WHEN transactions.category_source = 'manual' THEN transactions.category_id ELSE EXCLUDED.category_id END,
                  category_source = CASE WHEN transactions.category_source = 'manual' THEN transactions.category_source ELSE EXCLUDED.category_source END,
                  classifier_trace = CASE WHEN transactions.category_source = 'manual' THEN transactions.classifier_trace ELSE EXCLUDED.classifier_trace END,
                  payment_status = EXCLUDED.payment_status,
                  source = EXCLUDED.source,
                  actor_id = EXCLUDED.actor_id,
                  idempotency_key = EXCLUDED.idempotency_key,
                  metadata_json = EXCLUDED.metadata_json,
                  updated_at = EXCLUDED.updated_at
                ",
            )
            .await?;
        for row in rows {
            tx.execute(
                &stmt,
                &[
                    &row.transaction_id,
                    &row.account_id,
                    &row.transaction_date,
                    &row.raw_description,
                    &row.description,
                    &row.merchant_name,
                    &row.purpose,
                    &row.amount,
                    &row.tx_type,
                    &row.category_id,
                    &row.category_source,
                    &row.context,
                    &row.classifier_trace,
                    &row.payment_status,
                    &row.source,
                    &row.actor_id,
                    &row.idempotency_key,
                    &row.metadata_json,
                    &row.created_at,
                    &row.updated_at,
                    &row.enrichment_attempted_at,
                ],
            )
            .await?;
        }
        drop(stmt);
        tx.commit().await?;
        Ok(rows.len())
    }

    async fn upsert_rules(&self, rows: &[RuleRecord]) -> Result<usize> {
        if rows.is_empty() {
            return Ok(0);
        }
        let mut client = self.client().await?;
        let tx = client.transaction().await?;
        let stmt = tx
            .prepare(
                "
                INSERT INTO rules (
                  rule_id, body, status, actor_id, idempotency_key, created_at, updated_at
                ) VALUES ($1, $2, $3, $4, $5, $6, $7)
                ON CONFLICT (rule_id) DO UPDATE SET
                  body = EXCLUDED.body,
                  status = EXCLUDED.status,
                  actor_id = EXCLUDED.actor_id,
                  idempotency_key = EXCLUDED.idempotency_key,
                  updated_at = EXCLUDED.updated_at
                ",
            )
            .await?;
        for row in rows {
            tx.execute(
                &stmt,
                &[
                    &row.rule_id,
                    &row.body,
                    &row.status,
                    &row.actor_id,
                    &row.idempotency_key,
                    &row.created_at,
                    &row.updated_at,
                ],
            )
            .await?;
        }
        drop(stmt);
        tx.commit().await?;
        Ok(rows.len())
    }

    async fn upsert_categories(&self, rows: &[CategoryRecord]) -> Result<usize> {
        if rows.is_empty() {
            return Ok(0);
        }
        let mut client = self.client().await?;
        let tx = client.transaction().await?;
        let stmt = tx
            .prepare(
                "
                INSERT INTO categories (
                  category_id, name, parent_category_id, metadata_json, actor_id, updated_at
                ) VALUES ($1, $2, $3, $4, $5, $6)
                ON CONFLICT (category_id) DO UPDATE SET
                  name = EXCLUDED.name,
                  parent_category_id = EXCLUDED.parent_category_id,
                  metadata_json = EXCLUDED.metadata_json,
                  actor_id = EXCLUDED.actor_id,
                  updated_at = EXCLUDED.updated_at
                ",
            )
            .await?;
        for row in rows {
            tx.execute(
                &stmt,
                &[
                    &row.category_id,
                    &row.name,
                    &row.parent_category_id,
                    &row.metadata_json,
                    &row.actor_id,
                    &row.updated_at,
                ],
            )
            .await?;
        }
        drop(stmt);
        tx.commit().await?;
        Ok(rows.len())
    }

    async fn upsert_forecasts(&self, rows: &[ForecastRecord]) -> Result<usize> {
        if rows.is_empty() {
            return Ok(0);
        }
        let mut client = self.client().await?;
        let tx = client.transaction().await?;
        let stmt = tx
            .prepare(
                "
                INSERT INTO forecast (
                  forecast_id, due_date, description, amount, category_id, account_id,
                  status, recurrence, actor_id, idempotency_key, metadata_json, created_at,
                  updated_at, template_id, realized_transaction_id, realized_at
                ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16)
                ON CONFLICT (forecast_id) DO UPDATE SET
                  due_date = EXCLUDED.due_date,
                  description = EXCLUDED.description,
                  amount = EXCLUDED.amount,
                  category_id = EXCLUDED.category_id,
                  account_id = EXCLUDED.account_id,
                  status = EXCLUDED.status,
                  recurrence = EXCLUDED.recurrence,
                  actor_id = EXCLUDED.actor_id,
                  idempotency_key = EXCLUDED.idempotency_key,
                  metadata_json = EXCLUDED.metadata_json,
                  updated_at = EXCLUDED.updated_at,
                  template_id = EXCLUDED.template_id,
                  realized_transaction_id = EXCLUDED.realized_transaction_id,
                  realized_at = EXCLUDED.realized_at
                ",
            )
            .await?;
        for row in rows {
            tx.execute(
                &stmt,
                &[
                    &row.forecast_id,
                    &row.due_date,
                    &row.description,
                    &row.amount,
                    &row.category_id,
                    &row.account_id,
                    &row.status,
                    &row.recurrence,
                    &row.actor_id,
                    &row.idempotency_key,
                    &row.metadata_json,
                    &row.created_at,
                    &row.updated_at,
                    &row.template_id,
                    &row.realized_transaction_id,
                    &row.realized_at,
                ],
            )
            .await?;
        }
        drop(stmt);
        tx.commit().await?;
        Ok(rows.len())
    }

    async fn upsert_forecast_templates(&self, rows: &[ForecastTemplateRecord]) -> Result<usize> {
        if rows.is_empty() {
            return Ok(0);
        }
        let mut client = self.client().await?;
        let tx = client.transaction().await?;
        let stmt = tx
            .prepare(
                "
                INSERT INTO forecast_template (
                  template_id, kind, description, merchant_pattern, category_id, account_id,
                  amount, amount_lower, amount_upper, cadence, next_due_day,
                  start_date, end_date, remaining_count, source, confidence,
                  status, metadata_json, actor_id, idempotency_key, created_at, updated_at
                ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20, $21, $22)
                ON CONFLICT (template_id) DO UPDATE SET
                  kind = EXCLUDED.kind,
                  description = EXCLUDED.description,
                  merchant_pattern = EXCLUDED.merchant_pattern,
                  category_id = EXCLUDED.category_id,
                  account_id = EXCLUDED.account_id,
                  amount = EXCLUDED.amount,
                  amount_lower = EXCLUDED.amount_lower,
                  amount_upper = EXCLUDED.amount_upper,
                  cadence = EXCLUDED.cadence,
                  next_due_day = EXCLUDED.next_due_day,
                  start_date = EXCLUDED.start_date,
                  end_date = EXCLUDED.end_date,
                  remaining_count = EXCLUDED.remaining_count,
                  source = EXCLUDED.source,
                  confidence = EXCLUDED.confidence,
                  status = EXCLUDED.status,
                  metadata_json = EXCLUDED.metadata_json,
                  actor_id = EXCLUDED.actor_id,
                  idempotency_key = EXCLUDED.idempotency_key,
                  updated_at = EXCLUDED.updated_at
                ",
            )
            .await?;
        for row in rows {
            tx.execute(
                &stmt,
                &[
                    &row.template_id,
                    &row.kind,
                    &row.description,
                    &row.merchant_pattern,
                    &row.category_id,
                    &row.account_id,
                    &row.amount,
                    &row.amount_lower,
                    &row.amount_upper,
                    &row.cadence,
                    &row.next_due_day,
                    &row.start_date,
                    &row.end_date,
                    &row.remaining_count,
                    &row.source,
                    &row.confidence,
                    &row.status,
                    &row.metadata_json,
                    &row.actor_id,
                    &row.idempotency_key,
                    &row.created_at,
                    &row.updated_at,
                ],
            )
            .await?;
        }
        drop(stmt);
        tx.commit().await?;
        Ok(rows.len())
    }

    async fn list_forecast_templates(
        &self,
        kind: Option<&str>,
        status: Option<&str>,
    ) -> Result<Vec<ForecastTemplateRecord>> {
        let client = self.client().await?;
        let rows = client
            .query(
                "
                SELECT template_id, kind, description, merchant_pattern, category_id, account_id,
                       amount, amount_lower, amount_upper, cadence, next_due_day,
                       start_date, end_date, remaining_count, source, confidence,
                       status, metadata_json, actor_id, idempotency_key, created_at, updated_at
                FROM forecast_template
                WHERE ($1::text IS NULL OR kind = $1)
                  AND ($2::text IS NULL OR status = $2)
                ORDER BY created_at DESC
                ",
                &[&kind, &status],
            )
            .await?;
        rows.iter().map(forecast_template_record_from_row).collect()
    }

    async fn get_forecast_template(
        &self,
        template_id: &str,
    ) -> Result<Option<ForecastTemplateRecord>> {
        let client = self.client().await?;
        let row = client
            .query_opt(
                "
                SELECT template_id, kind, description, merchant_pattern, category_id, account_id,
                       amount, amount_lower, amount_upper, cadence, next_due_day,
                       start_date, end_date, remaining_count, source, confidence,
                       status, metadata_json, actor_id, idempotency_key, created_at, updated_at
                FROM forecast_template
                WHERE template_id = $1
                ",
                &[&template_id],
            )
            .await?;
        row.as_ref()
            .map(forecast_template_record_from_row)
            .transpose()
    }

    async fn upcoming_forecasts(
        &self,
        from: NaiveDate,
        until: NaiveDate,
    ) -> Result<Vec<ForecastRecord>> {
        let client = self.client().await?;
        let rows = client
            .query(
                "
                SELECT forecast_id, due_date, description, amount, category_id, account_id,
                       status, recurrence, actor_id, idempotency_key, metadata_json,
                       created_at, updated_at,
                       template_id, realized_transaction_id, realized_at
                FROM forecast
                WHERE LOWER(status) IN ('ativo', 'active')
                  AND due_date IS NOT NULL
                  AND due_date BETWEEN $1 AND $2
                ORDER BY due_date ASC, amount DESC
                ",
                &[&from, &until],
            )
            .await?;
        rows.iter().map(forecast_record_from_row).collect()
    }

    async fn list_forecasts(
        &self,
        status: Option<&str>,
        from: Option<NaiveDate>,
        until: Option<NaiveDate>,
    ) -> Result<Vec<ForecastRecord>> {
        let client = self.client().await?;
        let rows = client
            .query(
                "
                SELECT forecast_id, due_date, description, amount, category_id, account_id,
                       status, recurrence, actor_id, idempotency_key, metadata_json,
                       created_at, updated_at,
                       template_id, realized_transaction_id, realized_at
                FROM forecast
                WHERE ($1::text IS NULL OR status = $1)
                  AND ($2::date IS NULL OR due_date >= $2)
                  AND ($3::date IS NULL OR due_date <= $3)
                ORDER BY due_date ASC NULLS FIRST, amount DESC
                ",
                &[&status, &from, &until],
            )
            .await?;
        rows.iter().map(forecast_record_from_row).collect()
    }

    async fn get_forecast(&self, forecast_id: &str) -> Result<Option<ForecastRecord>> {
        let client = self.client().await?;
        let row = client
            .query_opt(
                "
                SELECT forecast_id, due_date, description, amount, category_id, account_id,
                       status, recurrence, actor_id, idempotency_key, metadata_json,
                       created_at, updated_at,
                       template_id, realized_transaction_id, realized_at
                FROM forecast
                WHERE forecast_id = $1
                ",
                &[&forecast_id],
            )
            .await?;
        row.as_ref().map(forecast_record_from_row).transpose()
    }

    async fn upsert_plan_scenarios(&self, rows: &[PlanScenarioRecord]) -> Result<usize> {
        if rows.is_empty() {
            return Ok(0);
        }
        let mut client = self.client().await?;
        let tx = client.transaction().await?;
        let stmt = tx
            .prepare(
                "
                INSERT INTO plan_scenario (
                  scenario_id, name, description, status, promoted_at,
                  metadata_json, actor_id, idempotency_key, created_at, updated_at
                ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
                ON CONFLICT (scenario_id) DO UPDATE SET
                  name = EXCLUDED.name,
                  description = EXCLUDED.description,
                  status = EXCLUDED.status,
                  promoted_at = EXCLUDED.promoted_at,
                  metadata_json = EXCLUDED.metadata_json,
                  actor_id = EXCLUDED.actor_id,
                  idempotency_key = EXCLUDED.idempotency_key,
                  updated_at = EXCLUDED.updated_at
                ",
            )
            .await?;
        for row in rows {
            tx.execute(
                &stmt,
                &[
                    &row.scenario_id,
                    &row.name,
                    &row.description,
                    &row.status,
                    &row.promoted_at,
                    &row.metadata_json,
                    &row.actor_id,
                    &row.idempotency_key,
                    &row.created_at,
                    &row.updated_at,
                ],
            )
            .await?;
        }
        drop(stmt);
        tx.commit().await?;
        Ok(rows.len())
    }

    async fn list_plan_scenarios(&self, status: Option<&str>) -> Result<Vec<PlanScenarioRecord>> {
        let client = self.client().await?;
        let rows = client
            .query(
                "
                SELECT scenario_id, name, description, status, promoted_at,
                       metadata_json, actor_id, idempotency_key, created_at, updated_at
                FROM plan_scenario
                WHERE ($1::text IS NULL OR status = $1)
                ORDER BY created_at DESC
                ",
                &[&status],
            )
            .await?;
        rows.iter().map(plan_scenario_record_from_row).collect()
    }

    async fn get_plan_scenario(&self, scenario_id: &str) -> Result<Option<PlanScenarioRecord>> {
        let client = self.client().await?;
        let row = client
            .query_opt(
                "
                SELECT scenario_id, name, description, status, promoted_at,
                       metadata_json, actor_id, idempotency_key, created_at, updated_at
                FROM plan_scenario
                WHERE scenario_id = $1
                ",
                &[&scenario_id],
            )
            .await?;
        row.as_ref().map(plan_scenario_record_from_row).transpose()
    }

    async fn set_plan_scenario_status(
        &self,
        scenario_id: &str,
        status: &str,
        actor_id: &str,
    ) -> Result<()> {
        let client = self.client().await?;
        let now = Utc::now();
        let promoted_at = (status == "promovido").then_some(now);
        let updated = client
            .execute(
                "
                UPDATE plan_scenario
                SET status = $2,
                    promoted_at = COALESCE($3, promoted_at),
                    actor_id = $4,
                    updated_at = $5
                WHERE scenario_id = $1
                ",
                &[&scenario_id, &status, &promoted_at, &actor_id, &now],
            )
            .await?;
        if updated == 0 {
            return Err(anyhow!("Cenário não encontrado: {scenario_id}"));
        }
        Ok(())
    }

    async fn upsert_plan_changes(&self, rows: &[PlanChangeRecord]) -> Result<usize> {
        if rows.is_empty() {
            return Ok(0);
        }
        let mut client = self.client().await?;
        let tx = client.transaction().await?;
        let stmt = tx
            .prepare(
                "
                INSERT INTO plan_change (
                  change_id, scenario_id, kind, target_forecast_id, target_template_id,
                  month, effective_from, amount, months_count, description,
                  category_id, account_id, status, payload_json, actor_id,
                  idempotency_key, created_at, updated_at
                ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18)
                ON CONFLICT (change_id) DO UPDATE SET
                  scenario_id = EXCLUDED.scenario_id,
                  kind = EXCLUDED.kind,
                  target_forecast_id = EXCLUDED.target_forecast_id,
                  target_template_id = EXCLUDED.target_template_id,
                  month = EXCLUDED.month,
                  effective_from = EXCLUDED.effective_from,
                  amount = EXCLUDED.amount,
                  months_count = EXCLUDED.months_count,
                  description = EXCLUDED.description,
                  category_id = EXCLUDED.category_id,
                  account_id = EXCLUDED.account_id,
                  status = EXCLUDED.status,
                  payload_json = EXCLUDED.payload_json,
                  actor_id = EXCLUDED.actor_id,
                  idempotency_key = EXCLUDED.idempotency_key,
                  updated_at = EXCLUDED.updated_at
                ",
            )
            .await?;
        for row in rows {
            tx.execute(
                &stmt,
                &[
                    &row.change_id,
                    &row.scenario_id,
                    &row.kind,
                    &row.target_forecast_id,
                    &row.target_template_id,
                    &row.month,
                    &row.effective_from,
                    &row.amount,
                    &row.months_count,
                    &row.description,
                    &row.category_id,
                    &row.account_id,
                    &row.status,
                    &row.payload_json,
                    &row.actor_id,
                    &row.idempotency_key,
                    &row.created_at,
                    &row.updated_at,
                ],
            )
            .await?;
        }
        drop(stmt);
        tx.commit().await?;
        Ok(rows.len())
    }

    async fn list_plan_changes(
        &self,
        scenario_id: &str,
        status: Option<&str>,
    ) -> Result<Vec<PlanChangeRecord>> {
        let client = self.client().await?;
        let rows = client
            .query(
                "
                SELECT change_id, scenario_id, kind, target_forecast_id, target_template_id,
                       month, effective_from, amount, months_count, description,
                       category_id, account_id, status, payload_json, actor_id,
                       idempotency_key, created_at, updated_at
                FROM plan_change
                WHERE scenario_id = $1
                  AND ($2::text IS NULL OR status = $2)
                ORDER BY created_at ASC
                ",
                &[&scenario_id, &status],
            )
            .await?;
        rows.iter().map(plan_change_record_from_row).collect()
    }

    async fn delete_plan_change(&self, change_id: &str) -> Result<()> {
        let client = self.client().await?;
        client
            .execute(
                "DELETE FROM plan_change WHERE change_id = $1",
                &[&change_id],
            )
            .await?;
        Ok(())
    }

    async fn delete_plan_scenario(&self, scenario_id: &str) -> Result<()> {
        let mut client = self.client().await?;
        let tx = client.transaction().await?;
        tx.execute(
            "DELETE FROM plan_change WHERE scenario_id = $1",
            &[&scenario_id],
        )
        .await?;
        tx.execute(
            "DELETE FROM plan_scenario WHERE scenario_id = $1",
            &[&scenario_id],
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }

    async fn find_forecast_by_idempotency_key(
        &self,
        idempotency_key: &str,
    ) -> Result<Option<ForecastRecord>> {
        let client = self.client().await?;
        let row = client
            .query_opt(
                "
                SELECT forecast_id, due_date, description, amount, category_id, account_id,
                       status, recurrence, actor_id, idempotency_key, metadata_json,
                       created_at, updated_at,
                       template_id, realized_transaction_id, realized_at
                FROM forecast
                WHERE idempotency_key = $1
                  AND status != 'descartado'
                ORDER BY created_at ASC
                LIMIT 1
                ",
                &[&idempotency_key],
            )
            .await?;
        row.as_ref().map(forecast_record_from_row).transpose()
    }

    async fn get_categories(&self) -> Result<Vec<CategoryRecord>> {
        let client = self.client().await?;
        if !table_exists(&client, "categories").await? {
            return Ok(Vec::new());
        }
        let rows = client
            .query(
                "
                SELECT category_id, name, parent_category_id, metadata_json, actor_id, updated_at
                FROM categories
                ORDER BY name ASC
                ",
                &[],
            )
            .await?;
        rows.iter().map(category_record_from_row).collect()
    }

    async fn apply_transaction_split(
        &self,
        split: &TransactionSplitRecord,
        lines: &[TransactionSplitLineRecord],
        items: &[ReceiptItemRecord],
    ) -> Result<()> {
        if lines.is_empty() {
            return Err(anyhow!("Split precisa ter pelo menos uma linha"));
        }

        let mut client = self.client().await?;
        let tx = client.transaction().await?;

        tx.execute(
            "
            UPDATE transaction_splits
            SET status = 'inactive', updated_at = CURRENT_TIMESTAMP
            WHERE parent_transaction_id = $1
              AND status = 'active'
              AND split_id <> $2
            ",
            &[&split.parent_transaction_id, &split.split_id],
        )
        .await?;
        tx.execute(
            "
            UPDATE transaction_split_lines
            SET status = 'inactive', updated_at = CURRENT_TIMESTAMP
            WHERE parent_transaction_id = $1
              AND status = 'active'
              AND split_id <> $2
            ",
            &[&split.parent_transaction_id, &split.split_id],
        )
        .await?;
        tx.execute(
            "
            UPDATE receipt_items
            SET status = 'inactive', updated_at = CURRENT_TIMESTAMP
            WHERE parent_transaction_id = $1
              AND status = 'active'
              AND COALESCE(split_id, '') <> $2
            ",
            &[&split.parent_transaction_id, &split.split_id],
        )
        .await?;

        tx.execute(
            "
            INSERT INTO transaction_splits (
              split_id, parent_transaction_id, payload_hash, status, source, notes,
              actor_id, idempotency_key, metadata_json, created_at, updated_at
            ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
            ON CONFLICT (split_id) DO UPDATE SET
              parent_transaction_id = EXCLUDED.parent_transaction_id,
              payload_hash = EXCLUDED.payload_hash,
              status = EXCLUDED.status,
              source = EXCLUDED.source,
              notes = EXCLUDED.notes,
              actor_id = EXCLUDED.actor_id,
              idempotency_key = EXCLUDED.idempotency_key,
              metadata_json = EXCLUDED.metadata_json,
              updated_at = EXCLUDED.updated_at
            ",
            &[
                &split.split_id,
                &split.parent_transaction_id,
                &split.payload_hash,
                &split.status,
                &split.source,
                &split.notes,
                &split.actor_id,
                &split.idempotency_key,
                &split.metadata_json,
                &split.created_at,
                &split.updated_at,
            ],
        )
        .await?;

        for line in lines {
            tx.execute(
                "
                INSERT INTO transaction_split_lines (
                  split_line_id, split_id, parent_transaction_id, line_index,
                  description, amount, category_id, category_source, context,
                  status, actor_id, idempotency_key, metadata_json, created_at, updated_at
                ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)
                ON CONFLICT (split_line_id) DO UPDATE SET
                  split_id = EXCLUDED.split_id,
                  parent_transaction_id = EXCLUDED.parent_transaction_id,
                  line_index = EXCLUDED.line_index,
                  description = EXCLUDED.description,
                  amount = EXCLUDED.amount,
                  category_id = EXCLUDED.category_id,
                  category_source = EXCLUDED.category_source,
                  context = EXCLUDED.context,
                  status = EXCLUDED.status,
                  actor_id = EXCLUDED.actor_id,
                  idempotency_key = EXCLUDED.idempotency_key,
                  metadata_json = EXCLUDED.metadata_json,
                  updated_at = EXCLUDED.updated_at
                ",
                &[
                    &line.split_line_id,
                    &line.split_id,
                    &line.parent_transaction_id,
                    &line.line_index,
                    &line.description,
                    &line.amount,
                    &line.category_id,
                    &line.category_source,
                    &line.context,
                    &line.status,
                    &line.actor_id,
                    &line.idempotency_key,
                    &line.metadata_json,
                    &line.created_at,
                    &line.updated_at,
                ],
            )
            .await?;
        }

        for item in items {
            tx.execute(
                "
                INSERT INTO receipt_items (
                  receipt_item_id, parent_transaction_id, split_id, split_line_id,
                  item_index, description, quantity, unit, unit_price, total_price,
                  code, store_name, status, actor_id, idempotency_key, metadata_json,
                  created_at, updated_at
                ) VALUES (
                  $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16,
                  $17, $18
                )
                ON CONFLICT (receipt_item_id) DO UPDATE SET
                  parent_transaction_id = EXCLUDED.parent_transaction_id,
                  split_id = EXCLUDED.split_id,
                  split_line_id = EXCLUDED.split_line_id,
                  item_index = EXCLUDED.item_index,
                  description = EXCLUDED.description,
                  quantity = EXCLUDED.quantity,
                  unit = EXCLUDED.unit,
                  unit_price = EXCLUDED.unit_price,
                  total_price = EXCLUDED.total_price,
                  code = EXCLUDED.code,
                  store_name = EXCLUDED.store_name,
                  status = EXCLUDED.status,
                  actor_id = EXCLUDED.actor_id,
                  idempotency_key = EXCLUDED.idempotency_key,
                  metadata_json = EXCLUDED.metadata_json,
                  updated_at = EXCLUDED.updated_at
                ",
                &[
                    &item.receipt_item_id,
                    &item.parent_transaction_id,
                    &item.split_id,
                    &item.split_line_id,
                    &item.item_index,
                    &item.description,
                    &item.quantity,
                    &item.unit,
                    &item.unit_price,
                    &item.total_price,
                    &item.code,
                    &item.store_name,
                    &item.status,
                    &item.actor_id,
                    &item.idempotency_key,
                    &item.metadata_json,
                    &item.created_at,
                    &item.updated_at,
                ],
            )
            .await?;
        }

        tx.commit().await?;
        Ok(())
    }

    async fn insert_audit_events(&self, rows: &[AuditEvent]) -> Result<usize> {
        if rows.is_empty() {
            return Ok(0);
        }
        let mut client = self.client().await?;
        let tx = client.transaction().await?;
        let stmt = tx
            .prepare(
                "
                INSERT INTO audit_log (
                  event_id, entity_type, entity_id, action, actor_id,
                  event_timestamp, idempotency_key, diff_json
                ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
                ON CONFLICT DO NOTHING
                ",
            )
            .await?;
        for row in rows {
            tx.execute(
                &stmt,
                &[
                    &row.event_id,
                    &row.entity_type,
                    &row.entity_id,
                    &row.action,
                    &row.actor_id,
                    &row.event_timestamp,
                    &row.idempotency_key,
                    &row.diff_json,
                ],
            )
            .await?;
        }
        drop(stmt);
        tx.commit().await?;
        Ok(rows.len())
    }

    async fn delete_transaction(&self, transaction_id: &str) -> Result<()> {
        let client = self.client().await?;
        let affected = client
            .execute(
                "DELETE FROM transactions WHERE transaction_id = $1",
                &[&transaction_id],
            )
            .await?;
        if affected == 0 {
            return Err(anyhow!("Transação {transaction_id} não encontrada"));
        }
        Ok(())
    }

    async fn annotate_transaction(
        &self,
        transaction_id: &str,
        category_id: Option<&str>,
        category_source: Option<&str>,
        classifier_trace: Option<&str>,
        actor_id: &str,
        idempotency_key: &str,
    ) -> Result<()> {
        let client = self.client().await?;
        let now = Utc::now();
        if self
            .resolve_split_line_target(transaction_id)
            .await?
            .is_some()
        {
            let affected = client
                .execute(
                    "
                    UPDATE transaction_split_lines
                    SET category_id = COALESCE($1, category_id),
                        category_source = COALESCE($2, category_source),
                        context = COALESCE($3, context),
                        actor_id = $4,
                        idempotency_key = $5,
                        updated_at = $6
                    WHERE split_line_id = $7
                      AND status IN ('active', 'confirmed')
                    ",
                    &[
                        &category_id,
                        &category_source,
                        &classifier_trace,
                        &actor_id,
                        &idempotency_key,
                        &now,
                        &transaction_id,
                    ],
                )
                .await?;
            if affected == 0 {
                return Err(anyhow!("Linha de split {transaction_id} não encontrada"));
            }
            return Ok(());
        }

        let affected = client
            .execute(
                "
                UPDATE transactions
                SET category_id = COALESCE($1, category_id),
                    category_source = COALESCE($2, category_source),
                    classifier_trace = COALESCE($3, classifier_trace),
                    actor_id = $4,
                    idempotency_key = $5,
                    updated_at = $6
                WHERE transaction_id = $7
                ",
                &[
                    &category_id,
                    &category_source,
                    &classifier_trace,
                    &actor_id,
                    &idempotency_key,
                    &now,
                    &transaction_id,
                ],
            )
            .await?;
        if affected == 0 {
            return Err(anyhow!("Transação {transaction_id} não encontrada"));
        }
        Ok(())
    }

    async fn update_transaction_anatomy(
        &self,
        transaction_id: &str,
        patch: TransactionAnatomyPatch<'_>,
        actor_id: &str,
        idempotency_key: &str,
    ) -> Result<()> {
        let client = self.client().await?;
        let now = Utc::now();
        if let Some(parent_id) = self.resolve_split_line_target(transaction_id).await? {
            let line_context = patch.context.or(patch.classifier_trace);
            let affected = client
                .execute(
                    "
                    UPDATE transaction_split_lines
                    SET description = COALESCE($1, description),
                        context = COALESCE($2, context),
                        actor_id = $3,
                        idempotency_key = $4,
                        updated_at = $5
                    WHERE split_line_id = $6
                      AND status IN ('active', 'confirmed')
                    ",
                    &[
                        &patch.description,
                        &line_context,
                        &actor_id,
                        &idempotency_key,
                        &now,
                        &transaction_id,
                    ],
                )
                .await?;
            if affected == 0 {
                return Err(anyhow!("Linha de split {transaction_id} não encontrada"));
            }

            if patch.merchant_name.is_some() || patch.purpose.is_some() {
                client
                    .execute(
                        "
                        UPDATE transactions
                        SET merchant_name = COALESCE($1, merchant_name),
                            purpose = COALESCE($2, purpose),
                            actor_id = $3,
                            idempotency_key = $4,
                            updated_at = $5
                        WHERE transaction_id = $6
                        ",
                        &[
                            &patch.merchant_name,
                            &patch.purpose,
                            &actor_id,
                            &idempotency_key,
                            &now,
                            &parent_id,
                        ],
                    )
                    .await?;
            }
            return Ok(());
        }

        let affected = client
            .execute(
                "
                UPDATE transactions
                SET description = COALESCE($1, description),
                    merchant_name = COALESCE($2, merchant_name),
                    purpose = COALESCE($3, purpose),
                    classifier_trace = COALESCE($4, classifier_trace),
                    context = COALESCE($5, context),
                    actor_id = $6,
                    idempotency_key = $7,
                    updated_at = $8
                WHERE transaction_id = $9
                ",
                &[
                    &patch.description,
                    &patch.merchant_name,
                    &patch.purpose,
                    &patch.classifier_trace,
                    &patch.context,
                    &actor_id,
                    &idempotency_key,
                    &now,
                    &transaction_id,
                ],
            )
            .await?;
        if affected == 0 {
            return Err(anyhow!("Transação {transaction_id} não encontrada"));
        }
        Ok(())
    }

    async fn set_commitment_tier(
        &self,
        transaction_id: &str,
        tier: Option<&str>,
        actor_id: &str,
        idempotency_key: &str,
    ) -> Result<()> {
        let client = self.client().await?;
        match tier {
            Some(tier) => {
                let now = Utc::now();
                client
                    .execute(
                        "
                        INSERT INTO transaction_tier (
                          transaction_id, tier, actor_id, idempotency_key, updated_at
                        ) VALUES ($1, $2, $3, $4, $5)
                        ON CONFLICT (transaction_id) DO UPDATE SET
                          tier = EXCLUDED.tier,
                          actor_id = EXCLUDED.actor_id,
                          idempotency_key = EXCLUDED.idempotency_key,
                          updated_at = EXCLUDED.updated_at
                        ",
                        &[&transaction_id, &tier, &actor_id, &idempotency_key, &now],
                    )
                    .await?;
            }
            None => {
                client
                    .execute(
                        "DELETE FROM transaction_tier WHERE transaction_id = $1",
                        &[&transaction_id],
                    )
                    .await?;
            }
        }
        Ok(())
    }

    async fn commitment_tier_overrides(&self) -> Result<Vec<(String, String)>> {
        let client = self.client().await?;
        let rows = client
            .query(
                "SELECT transaction_id, tier FROM transaction_tier ORDER BY transaction_id ASC",
                &[],
            )
            .await?;
        rows.into_iter()
            .map(|row| Ok((row.try_get(0)?, row.try_get(1)?)))
            .collect()
    }

    async fn find_transactions_by_description(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<TransactionRecord>> {
        let pattern = format!("%{}%", query.to_ascii_lowercase());
        let limit = limit as i64;
        let client = self.client().await?;
        let rows = client
            .query(
                "
                SELECT
                  transaction_id, account_id, transaction_date, raw_description, description,
                  merchant_name, purpose, amount, tx_type, category_id,
                  category_source, context, classifier_trace, payment_status, source,
                  actor_id, idempotency_key, metadata_json, created_at, updated_at,
                  enrichment_attempted_at
                FROM v_transactions_reportable
                WHERE LOWER(raw_description) LIKE $1
                   OR LOWER(COALESCE(description, '')) LIKE $1
                   OR LOWER(COALESCE(merchant_name, '')) LIKE $1
                ORDER BY transaction_date DESC, ABS(amount_cents) DESC, transaction_id ASC
                LIMIT $2
                ",
                &[&pattern, &limit],
            )
            .await?;
        rows.iter().map(transaction_record_from_row).collect()
    }

    async fn latest_uncategorized_transactions(
        &self,
        limit: usize,
    ) -> Result<Vec<TransactionRecord>> {
        let limit = limit as i64;
        let client = self.client().await?;
        let rows = client
            .query(
                "
                SELECT
                  transaction_id, account_id, transaction_date, raw_description, description,
                  merchant_name, purpose, amount, tx_type, category_id,
                  category_source, context, classifier_trace, payment_status, source,
                  actor_id, idempotency_key, metadata_json, created_at, updated_at,
                  enrichment_attempted_at
                FROM v_transactions_reportable
                WHERE context IS NULL
                ORDER BY transaction_date DESC, ABS(amount_cents) DESC, transaction_id ASC
                LIMIT $1
                ",
                &[&limit],
            )
            .await?;
        rows.iter().map(transaction_record_from_row).collect()
    }

    async fn pending_human_descriptions(&self, limit: usize) -> Result<Vec<TransactionRecord>> {
        let limit = limit as i64;
        let client = self.client().await?;
        let rows = client
            .query(
                "
                SELECT
                  transaction_id, account_id, transaction_date, raw_description, description,
                  merchant_name, purpose, amount, tx_type, category_id,
                  category_source, context, classifier_trace, payment_status, source,
                  actor_id, idempotency_key, metadata_json, created_at, updated_at,
                  enrichment_attempted_at
                FROM v_transactions_reportable
                WHERE (description IS NULL OR TRIM(description) = '')
                  AND ABS(amount_cents) > 0
                ORDER BY transaction_date DESC, ABS(amount_cents) DESC, transaction_id ASC
                LIMIT $1
                ",
                &[&limit],
            )
            .await?;
        rows.iter().map(transaction_record_from_row).collect()
    }

    async fn pending_merchants(&self, limit: usize) -> Result<Vec<TransactionRecord>> {
        let limit = limit as i64;
        let client = self.client().await?;
        let rows = client
            .query(
                "
                SELECT
                  transaction_id, account_id, transaction_date, raw_description, description,
                  merchant_name, purpose, amount, tx_type, category_id,
                  category_source, context, classifier_trace, payment_status, source,
                  actor_id, idempotency_key, metadata_json, created_at, updated_at,
                  enrichment_attempted_at
                FROM v_transactions_reportable
                WHERE (merchant_name IS NULL OR TRIM(merchant_name) = '')
                  AND category_source != 'unclassified'
                ORDER BY transaction_date DESC, ABS(amount_cents) DESC, transaction_id ASC
                LIMIT $1
                ",
                &[&limit],
            )
            .await?;
        rows.iter().map(transaction_record_from_row).collect()
    }

    async fn pending_purposes(
        &self,
        min_abs_amount: Decimal,
        limit: usize,
    ) -> Result<Vec<TransactionRecord>> {
        let min_cents = (min_abs_amount.abs() * Decimal::from(100_i64))
            .round()
            .to_i64()
            .unwrap_or(0);
        let limit = limit as i64;
        let client = self.client().await?;
        let rows = client
            .query(
                "
                SELECT
                  transaction_id, account_id, transaction_date, raw_description, description,
                  merchant_name, purpose, amount, tx_type, category_id,
                  category_source, context, classifier_trace, payment_status, source,
                  actor_id, idempotency_key, metadata_json, created_at, updated_at,
                  enrichment_attempted_at
                FROM v_transactions_reportable
                WHERE (purpose IS NULL OR TRIM(purpose) = '')
                  AND ABS(CAST(amount_cents AS BIGINT)) >= $1
                  AND category_id IS NOT NULL
                ORDER BY transaction_date DESC, ABS(amount_cents) DESC, transaction_id ASC
                LIMIT $2
                ",
                &[&min_cents, &limit],
            )
            .await?;
        rows.iter().map(transaction_record_from_row).collect()
    }

    async fn count_pending_human_descriptions(&self) -> Result<i64> {
        let client = self.client().await?;
        let row = client
            .query_one(
                "
                SELECT COUNT(*)
                FROM v_transactions_reportable
                WHERE (description IS NULL OR TRIM(description) = '')
                  AND ABS(amount_cents) > 0
                ",
                &[],
            )
            .await?;
        Ok(row.try_get(0)?)
    }

    async fn count_pending_merchants(&self) -> Result<i64> {
        let client = self.client().await?;
        let row = client
            .query_one(
                "
                SELECT COUNT(*)
                FROM v_transactions_reportable
                WHERE (merchant_name IS NULL OR TRIM(merchant_name) = '')
                  AND category_source != 'unclassified'
                ",
                &[],
            )
            .await?;
        Ok(row.try_get(0)?)
    }

    async fn count_pending_purposes(&self, min_abs_amount: Decimal) -> Result<i64> {
        let min_cents = (min_abs_amount.abs() * Decimal::from(100_i64))
            .round()
            .to_i64()
            .unwrap_or(0);
        let client = self.client().await?;
        let row = client
            .query_one(
                "
                SELECT COUNT(*)
                FROM v_transactions_reportable
                WHERE (purpose IS NULL OR TRIM(purpose) = '')
                  AND ABS(CAST(amount_cents AS BIGINT)) >= $1
                  AND category_id IS NOT NULL
                ",
                &[&min_cents],
            )
            .await?;
        Ok(row.try_get(0)?)
    }

    async fn existing_transaction_ids(&self, ids: &[String]) -> Result<BTreeSet<String>> {
        if ids.is_empty() {
            return Ok(BTreeSet::new());
        }
        let placeholders = (1..=ids.len())
            .map(|index| format!("${index}"))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "SELECT transaction_id FROM transactions WHERE transaction_id IN ({placeholders})"
        );
        let params: Vec<&(dyn ToSql + Sync)> = ids.iter().map(|id| id as _).collect();
        let client = self.client().await?;
        let rows = client.query(&sql, &params).await?;
        let mut found = BTreeSet::new();
        for row in rows {
            found.insert(row.try_get::<_, String>(0)?);
        }
        Ok(found)
    }

    async fn transaction_by_id(&self, transaction_id: &str) -> Result<Option<TransactionRecord>> {
        let client = self.client().await?;
        let row = client
            .query_opt(
                "
                SELECT
                  transaction_id, account_id, transaction_date, raw_description, description,
                  merchant_name, purpose, amount, tx_type, category_id,
                  category_source, context, classifier_trace, payment_status, source,
                  actor_id, idempotency_key, metadata_json, created_at, updated_at,
                  enrichment_attempted_at
                FROM transactions
                WHERE transaction_id = $1
                ",
                &[&transaction_id],
            )
            .await?;
        row.as_ref().map(transaction_record_from_row).transpose()
    }

    async fn transaction_split_detail(
        &self,
        transaction_id: &str,
    ) -> Result<Option<TransactionSplitDetail>> {
        let Some(parent) = self.transaction_by_id(transaction_id).await? else {
            return Ok(None);
        };
        let client = self.client().await?;
        let split = client
            .query_opt(
                "
                SELECT
                  split_id, parent_transaction_id, payload_hash, status, source,
                  notes, actor_id, idempotency_key, created_at, updated_at,
                  metadata_json
                FROM transaction_splits
                WHERE parent_transaction_id = $1
                  AND status = 'active'
                ORDER BY updated_at DESC, split_id DESC
                LIMIT 1
                ",
                &[&transaction_id],
            )
            .await?
            .as_ref()
            .map(split_record_from_row)
            .transpose()?;
        let Some(active_split) = split.clone() else {
            return Ok(Some(TransactionSplitDetail {
                parent,
                split: None,
                lines: Vec::new(),
                items: Vec::new(),
            }));
        };

        let line_rows = client
            .query(
                "
                SELECT
                  split_line_id, split_id, parent_transaction_id, line_index,
                  description, amount, category_id, category_source, context,
                  status, actor_id, idempotency_key, metadata_json, created_at,
                  updated_at
                FROM transaction_split_lines
                WHERE split_id = $1
                  AND status = 'active'
                ORDER BY line_index ASC
                ",
                &[&active_split.split_id],
            )
            .await?;
        let lines = line_rows
            .iter()
            .map(split_line_record_from_row)
            .collect::<Result<Vec<_>>>()?;

        let item_rows = client
            .query(
                "
                SELECT
                  receipt_item_id, parent_transaction_id, split_id, split_line_id,
                  item_index, description, quantity, unit, unit_price, total_price,
                  code, store_name, status, actor_id, idempotency_key, created_at,
                  updated_at, metadata_json
                FROM receipt_items
                WHERE split_id = $1
                  AND status = 'active'
                ORDER BY item_index ASC
                ",
                &[&active_split.split_id],
            )
            .await?;
        let items = item_rows
            .iter()
            .map(receipt_item_record_from_row)
            .collect::<Result<Vec<_>>>()?;

        Ok(Some(TransactionSplitDetail {
            parent,
            split,
            lines,
            items,
        }))
    }

    async fn clear_transaction_split(
        &self,
        transaction_id: &str,
        actor_id: &str,
        idempotency_key: &str,
        _reason: Option<&str>,
    ) -> Result<()> {
        let mut client = self.client().await?;
        let tx = client.transaction().await?;
        tx.execute(
            "
            UPDATE transaction_splits
            SET status = 'inactive',
                actor_id = $1,
                idempotency_key = $2,
                updated_at = CURRENT_TIMESTAMP
            WHERE parent_transaction_id = $3
              AND status = 'active'
            ",
            &[&actor_id, &idempotency_key, &transaction_id],
        )
        .await?;
        tx.execute(
            "
            UPDATE transaction_split_lines
            SET status = 'inactive',
                actor_id = $1,
                idempotency_key = $2,
                updated_at = CURRENT_TIMESTAMP
            WHERE parent_transaction_id = $3
              AND status = 'active'
            ",
            &[&actor_id, &idempotency_key, &transaction_id],
        )
        .await?;
        tx.execute(
            "
            UPDATE receipt_items
            SET status = 'inactive',
                actor_id = $1,
                idempotency_key = $2,
                updated_at = CURRENT_TIMESTAMP
            WHERE parent_transaction_id = $3
              AND status = 'active'
            ",
            &[&actor_id, &idempotency_key, &transaction_id],
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }

    async fn split_candidates(&self, since: NaiveDate) -> Result<Vec<SplitCandidateRow>> {
        let client = self.client().await?;
        let rows = client
            .query(
                "
                WITH unsplit_transactions AS (
                  SELECT t.*
                  FROM transactions t
                  WHERE t.transaction_date >= $1
                    AND NOT EXISTS (
                      SELECT 1
                      FROM transaction_splits s
                      WHERE s.parent_transaction_id = t.transaction_id
                        AND s.status = 'active'
                    )
                )
                SELECT
                  t.transaction_id,
                  t.transaction_date,
                  COALESCE(t.description, t.merchant_name, t.raw_description) AS description,
                  t.amount,
                  t.account_id,
                  t.category_id,
                  t.classifier_trace,
                  p.policy_id,
                  p.name,
                  p.match_type
                FROM unsplit_transactions t
                JOIN split_review_policies p
                  ON p.status = 'active'
                 AND (
                   (p.match_type = 'description_contains'
                    AND STRPOS(LOWER(t.raw_description), LOWER(p.match_value)) > 0)
                   OR (p.match_type = 'category_prefix'
                       AND LEFT(COALESCE(t.category_id, ''), LENGTH(p.match_value)) = p.match_value)
                   OR (p.match_type = 'account_id'
                       AND COALESCE(t.account_id, '') = p.match_value)
                 )
                WHERE p.min_abs_amount IS NULL OR ABS(t.amount) >= p.min_abs_amount
                ORDER BY t.transaction_date DESC, ABS(t.amount) DESC,
                         t.transaction_id ASC, p.policy_id ASC
                LIMIT 100
                ",
                &[&since],
            )
            .await?;
        rows.into_iter()
            .map(|row| {
                Ok(SplitCandidateRow {
                    transaction_id: row.try_get(0)?,
                    transaction_date: row.try_get(1)?,
                    description: row.try_get(2)?,
                    amount: row.try_get(3)?,
                    account_id: row.try_get(4)?,
                    category_id: row.try_get(5)?,
                    context: row.try_get(6)?,
                    policy_id: row.try_get(7)?,
                    policy_name: row.try_get(8)?,
                    match_type: row.try_get(9)?,
                })
            })
            .collect()
    }

    async fn item_prices(
        &self,
        query: &str,
        since: Option<NaiveDate>,
    ) -> Result<Vec<ItemPriceRow>> {
        let query_filter = if query.trim().is_empty() {
            None
        } else {
            Some(query.trim())
        };
        let client = self.client().await?;
        let rows = client
            .query(
                "
                SELECT
                  t.transaction_id,
                  t.transaction_date,
                  i.description,
                  i.quantity,
                  i.unit,
                  i.unit_price,
                  i.total_price,
                  i.code,
                  i.store_name,
                  t.description
                FROM receipt_items i
                JOIN transactions t
                  ON t.transaction_id = i.parent_transaction_id
                WHERE i.status = 'active'
                  AND ($1::text IS NULL OR STRPOS(LOWER(i.description), LOWER($1)) > 0)
                  AND ($2::date IS NULL OR t.transaction_date >= $2)
                ORDER BY t.transaction_date DESC, i.description ASC, i.receipt_item_id ASC
                LIMIT 100
                ",
                &[&query_filter, &since],
            )
            .await?;
        rows.into_iter()
            .map(|row| {
                Ok(ItemPriceRow {
                    transaction_id: row.try_get(0)?,
                    transaction_date: row.try_get(1)?,
                    description: row.try_get(2)?,
                    quantity: row.try_get(3)?,
                    unit: row.try_get(4)?,
                    unit_price: row.try_get(5)?,
                    total_price: row.try_get(6)?,
                    code: row.try_get(7)?,
                    store_name: row.try_get(8)?,
                    parent_description: row.try_get(9)?,
                })
            })
            .collect()
    }

    async fn all_rules(&self) -> Result<Vec<RuleRecord>> {
        let client = self.client().await?;
        let rows = client
            .query(
                "
                SELECT rule_id, body, status, actor_id, idempotency_key, created_at, updated_at
                FROM rules
                ORDER BY rule_id ASC
                ",
                &[],
            )
            .await?;
        rows.iter().map(rule_record_from_row).collect()
    }

    async fn active_rules(&self) -> Result<Vec<RuleRecord>> {
        let client = self.client().await?;
        let rows = client
            .query(
                "
                SELECT rule_id, body, status, actor_id, idempotency_key, created_at, updated_at
                FROM rules
                WHERE LOWER(status) = 'active'
                ORDER BY rule_id ASC
                ",
                &[],
            )
            .await?;
        rows.iter().map(rule_record_from_row).collect()
    }

    async fn internal_categories(&self) -> Result<BTreeSet<String>> {
        let client = self.client().await?;
        if !table_exists(&client, "internal_categories").await? {
            return Ok(BTreeSet::new());
        }
        let rows = client
            .query(
                "SELECT category_id FROM internal_categories ORDER BY category_id ASC",
                &[],
            )
            .await?;
        let mut out = BTreeSet::new();
        for row in rows {
            out.insert(row.try_get::<_, String>(0)?);
        }
        Ok(out)
    }

    async fn list_all_category_ids(&self) -> Result<BTreeSet<String>> {
        let client = self.client().await?;
        let mut set = BTreeSet::new();
        if table_exists(&client, "categories").await? {
            let rows = client
                .query("SELECT category_id FROM categories", &[])
                .await?;
            for row in rows {
                let id: String = row.try_get(0)?;
                if !id.trim().is_empty() {
                    set.insert(id);
                }
            }
        }
        if table_exists(&client, "transactions").await? {
            let rows = client
                .query(
                    "SELECT DISTINCT category_id FROM transactions WHERE category_id IS NOT NULL",
                    &[],
                )
                .await?;
            for row in rows {
                let id: String = row.try_get(0)?;
                if !id.trim().is_empty() {
                    set.insert(id);
                }
            }
        }
        Ok(set)
    }

    async fn transactions_with_context(&self, limit: usize) -> Result<Vec<TransactionContextRow>> {
        let limit = limit as i64;
        let client = self.client().await?;
        let rows = client
            .query(
                "
                SELECT
                  t.transaction_id,
                  t.transaction_date,
                  t.raw_description,
                  t.amount,
                  t.account_id,
                  a.label,
                  t.category_id,
                  t.context,
                  t.payment_status,
                  t.source
                FROM v_transactions_reportable t
                LEFT JOIN accounts a ON a.account_id = t.account_id
                WHERE t.context IS NOT NULL
                  AND TRIM(t.context) <> ''
                ORDER BY t.transaction_date DESC, ABS(t.amount) DESC, t.transaction_id ASC
                LIMIT $1
                ",
                &[&limit],
            )
            .await?;
        rows.into_iter()
            .map(|row| {
                Ok(TransactionContextRow {
                    transaction_id: row.try_get(0)?,
                    transaction_date: row.try_get(1)?,
                    description: row.try_get(2)?,
                    amount: row.try_get(3)?,
                    account_id: row.try_get(4)?,
                    account_label: row.try_get(5)?,
                    category_id: row.try_get(6)?,
                    context: row.try_get(7)?,
                    payment_status: row.try_get(8)?,
                    source: row.try_get(9)?,
                })
            })
            .collect()
    }

    async fn count_transactions_with_context(&self) -> Result<i64> {
        let client = self.client().await?;
        let row = client
            .query_one(
                "
                SELECT COUNT(*)
                FROM v_transactions_reportable
                WHERE context IS NOT NULL
                  AND TRIM(context) <> ''
                ",
                &[],
            )
            .await?;
        Ok(row.try_get(0)?)
    }

    async fn latest_pluggy_transaction_date(&self) -> Result<Option<NaiveDate>> {
        let client = self.client().await?;
        let row = client
            .query_one(
                "SELECT MAX(transaction_date) FROM transactions WHERE source = 'pluggy'",
                &[],
            )
            .await?;
        let value: Option<NaiveDate> = row.try_get(0)?;
        Ok(value)
    }

    async fn daily_pulse(&self, since: NaiveDate) -> Result<Vec<DailyPulseItem>> {
        let client = self.client().await?;
        let rows = client
            .query(
                "
                SELECT
                  transaction_id, transaction_date, description, amount,
                  category_id, source, payment_status, account_id
                FROM v_daily_pulse
                WHERE transaction_date >= $1
                ORDER BY transaction_date DESC, amount::text ASC, transaction_id ASC
                ",
                &[&since],
            )
            .await?;
        rows.into_iter()
            .map(|row| {
                Ok(DailyPulseItem {
                    transaction_id: row.try_get(0)?,
                    transaction_date: row.try_get(1)?,
                    description: row.try_get(2)?,
                    amount: row.try_get(3)?,
                    category_id: row.try_get(4)?,
                    source: row.try_get(5)?,
                    payment_status: row.try_get(6)?,
                    account_id: row.try_get(7)?,
                })
            })
            .collect()
    }

    async fn effective_transactions_window(
        &self,
        account_id: Option<&str>,
        since: NaiveDate,
        until: NaiveDate,
    ) -> Result<Vec<TransactionRecord>> {
        let client = self.client().await?;
        let rows = client
            .query(
                "
                SELECT
                  transaction_id, account_id, transaction_date, raw_description, description,
                  merchant_name, purpose, amount, tx_type, category_id,
                  category_source, context, classifier_trace, payment_status, source,
                  actor_id, idempotency_key, metadata_json, created_at, updated_at,
                  enrichment_attempted_at
                FROM v_transactions_reportable
                WHERE transaction_date >= $1
                  AND transaction_date <= $2
                  AND ($3::text IS NULL OR account_id = $3)
                ORDER BY transaction_date DESC, ABS(amount_cents) DESC, transaction_id ASC
                ",
                &[&since, &until, &account_id],
            )
            .await?;
        rows.iter().map(transaction_record_from_row).collect()
    }

    async fn transactions_in_date_range(
        &self,
        account_id: Option<&str>,
        from: NaiveDate,
        to: NaiveDate,
    ) -> Result<Vec<TransactionRecord>> {
        let client = self.client().await?;
        let rows = client
            .query(
                "
                SELECT
                  transaction_id, account_id, transaction_date, raw_description, description,
                  merchant_name, purpose, amount, tx_type, category_id,
                  category_source, context, classifier_trace, payment_status, source,
                  actor_id, idempotency_key, metadata_json, created_at, updated_at,
                  enrichment_attempted_at
                FROM transactions
                WHERE transaction_date >= $1
                  AND transaction_date <= $2
                  AND ($3::text IS NULL OR account_id = $3)
                ORDER BY transaction_date ASC, transaction_id ASC
                ",
                &[&from, &to, &account_id],
            )
            .await?;
        rows.iter().map(transaction_record_from_row).collect()
    }

    async fn monthly_spend(&self, month_ref: Option<&str>) -> Result<Vec<MonthlySpendRow>> {
        let client = self.client().await?;
        let rows = client
            .query(
                "
                SELECT month_ref, category_id, account_id, expenses, expense_count
                FROM v_monthly_spend
                WHERE ($1::text IS NULL OR month_ref = $1)
                ORDER BY month_ref DESC, expenses::text DESC, category_id ASC, account_id ASC
                ",
                &[&month_ref],
            )
            .await?;
        rows.into_iter()
            .map(|row| {
                let expenses: Decimal = row.try_get(3)?;
                Ok(MonthlySpendRow {
                    month_ref: row.try_get(0)?,
                    category_id: row.try_get(1)?,
                    account_id: row.try_get(2)?,
                    expenses: sqlite_real_decimal(expenses),
                    expense_count: row.try_get(4)?,
                })
            })
            .collect()
    }

    async fn cashflow(&self, months: usize) -> Result<Vec<CashflowRow>> {
        let client = self.client().await?;
        let rows = client
            .query(
                "
                SELECT
                  TO_CHAR(t.transaction_date, 'YYYY-MM') AS month_ref,
                  CAST(t.amount_cents AS BIGINT),
                  COALESCE(t.category_id, '') AS category_id
                FROM v_transactions_reportable t
                JOIN accounts a ON a.account_id = t.account_id
                WHERE a.account_type IN ('checking', 'bank')
                  AND COALESCE(t.category_id, '') != 'transfer-internal'
                ",
                &[],
            )
            .await?;
        let mut by_month: BTreeMap<String, (i64, i64, i64)> = BTreeMap::new();
        for row in rows {
            let month_ref: String = row.try_get(0)?;
            let cents: i64 = row.try_get(1)?;
            let category_id: String = row.try_get(2)?;
            let bucket = by_month.entry(month_ref).or_insert((0, 0, 0));
            if cents < 0 {
                bucket.1 += cents.abs();
            } else if category_id == "cashback" {
                bucket.2 += cents;
            } else {
                bucket.0 += cents;
            }
        }
        let mut out: Vec<CashflowRow> = by_month
            .into_iter()
            .map(|(month_ref, (inc, exp, er))| CashflowRow {
                month_ref,
                income: Decimal::new(inc, 2),
                expenses: Decimal::new(exp, 2),
                expense_reduction: Decimal::new(er, 2),
                net: Decimal::new(inc + er - exp, 2),
                opening_balance: None,
                closing_balance: None,
            })
            .collect();
        out.sort_by(|a, b| b.month_ref.cmp(&a.month_ref));
        out.truncate(months);
        Ok(out)
    }

    async fn cashflow_month(&self, month_ref: &str) -> Result<CashflowRow> {
        let client = self.client().await?;
        let rows = client
            .query(
                "
                SELECT
                  CAST(t.amount_cents AS BIGINT),
                  COALESCE(t.category_id, '') AS category_id
                FROM v_transactions_reportable t
                JOIN accounts a ON a.account_id = t.account_id
                WHERE a.account_type IN ('checking', 'bank')
                  AND COALESCE(t.category_id, '') != 'transfer-internal'
                  AND TO_CHAR(t.transaction_date, 'YYYY-MM') = $1
                ",
                &[&month_ref],
            )
            .await?;
        let mut income_cents: i64 = 0;
        let mut expense_cents: i64 = 0;
        let mut reduction_cents: i64 = 0;
        for row in rows {
            let cents: i64 = row.try_get(0)?;
            let category_id: String = row.try_get(1)?;
            if cents < 0 {
                expense_cents += cents.abs();
            } else if category_id == "cashback" {
                reduction_cents += cents;
            } else {
                income_cents += cents;
            }
        }

        let target_month_start = NaiveDate::parse_from_str(&format!("{month_ref}-01"), "%Y-%m-%d")
            .with_context(|| format!("month_ref inválido: {month_ref} (esperado YYYY-MM)"))?;
        let opening_anchor = target_month_start
            .checked_sub_days(Days::new(1))
            .context("Falha ao calcular dia anterior ao início do mês")?;
        let closing_anchor = last_day_of_target_month(target_month_start, Utc::now().date_naive())?;

        let opening = self.checking_balance_at(opening_anchor).await?;
        let closing = self.checking_balance_at(closing_anchor).await?;

        Ok(CashflowRow {
            month_ref: month_ref.to_string(),
            income: Decimal::new(income_cents, 2),
            expenses: Decimal::new(expense_cents, 2),
            expense_reduction: Decimal::new(reduction_cents, 2),
            net: Decimal::new(income_cents + reduction_cents - expense_cents, 2),
            opening_balance: opening.map(|b| b.balance),
            closing_balance: closing.map(|b| b.balance),
        })
    }

    async fn cashflow_reportable(&self) -> Result<Vec<CashflowRow>> {
        let client = self.client().await?;
        let rows = client
            .query(
                "
                SELECT month_ref, income, expenses, expense_reduction, net
                FROM v_cashflow
                ORDER BY month_ref ASC
                ",
                &[],
            )
            .await?;
        rows.into_iter()
            .map(|row| {
                let income: Decimal = row.try_get(1)?;
                let expenses: Decimal = row.try_get(2)?;
                let expense_reduction: Decimal = row.try_get(3)?;
                let net: Decimal = row.try_get(4)?;
                Ok(CashflowRow {
                    month_ref: row.try_get(0)?,
                    income: sqlite_real_decimal(income),
                    expenses: sqlite_real_decimal(expenses),
                    expense_reduction: sqlite_real_decimal(expense_reduction),
                    net: sqlite_real_decimal(net),
                    opening_balance: None,
                    closing_balance: None,
                })
            })
            .collect()
    }

    async fn checking_balance_at(&self, target: NaiveDate) -> Result<Option<CheckingBalance>> {
        let client = self.client().await?;
        let account_rows = client
            .query(
                "
                SELECT account_id
                FROM accounts
                WHERE account_type IN ('checking', 'bank')
                ORDER BY account_id
                ",
                &[],
            )
            .await?;
        let account_ids: Vec<String> = account_rows
            .into_iter()
            .map(|row| row.try_get(0))
            .collect::<std::result::Result<Vec<_>, _>>()?;

        if account_ids.is_empty() {
            return Ok(Some(CheckingBalance {
                balance: Decimal::ZERO,
                accounts_considered: 0,
                snapshot_anchor_date: None,
            }));
        }

        let mut total_cents: i64 = 0;
        let mut latest_anchor: Option<NaiveDate> = None;

        for account_id in &account_ids {
            let anchor = client
                .query_opt(
                    "
                    SELECT snapshot_date, balance
                    FROM account_snapshots
                    WHERE account_id = $1
                      AND snapshot_date <= $2
                    ORDER BY snapshot_date DESC, created_at DESC
                    LIMIT 1
                    ",
                    &[account_id, &target],
                )
                .await?;
            let Some(anchor) = anchor else {
                return Ok(None);
            };
            let anchor_date: NaiveDate = anchor.try_get(0)?;
            let snapshot_balance: Option<Decimal> = anchor.try_get(1)?;
            let snapshot_cents = decimal_to_cents(snapshot_balance.unwrap_or(Decimal::ZERO))?;

            let delta_row = client
                .query_one(
                    "
                    SELECT CAST(COALESCE(SUM(amount_cents), 0) AS BIGINT)
                    FROM v_transactions_reportable
                    WHERE account_id = $1
                      AND transaction_date > $2
                      AND transaction_date <= $3
                    ",
                    &[account_id, &anchor_date, &target],
                )
                .await?;
            let delta_cents: i64 = delta_row.try_get(0)?;

            total_cents = total_cents
                .checked_add(snapshot_cents)
                .and_then(|value| value.checked_add(delta_cents))
                .context("Overflow ao agregar saldo de contas correntes")?;
            latest_anchor = Some(match latest_anchor {
                Some(prev) if prev > anchor_date => prev,
                _ => anchor_date,
            });
        }

        Ok(Some(CheckingBalance {
            balance: Decimal::new(total_cents, 2),
            accounts_considered: account_ids.len(),
            snapshot_anchor_date: latest_anchor,
        }))
    }

    async fn forecast_vs_actual(
        &self,
        month_ref: Option<&str>,
    ) -> Result<Vec<ForecastVsActualRow>> {
        let client = self.client().await?;
        let rows = client
            .query(
                "
                SELECT
                  forecast_id,
                  month_ref,
                  due_date,
                  description,
                  account_id,
                  category_id,
                  forecast_amount,
                  actual_amount,
                  variance,
                  status
                FROM v_forecast_vs_actual
                WHERE ($1::text IS NULL OR month_ref = $1)
                ORDER BY month_ref DESC, due_date ASC NULLS FIRST, description ASC
                ",
                &[&month_ref],
            )
            .await?;
        rows.into_iter()
            .map(|row| {
                let actual_amount: Decimal = row.try_get(7)?;
                let variance: Decimal = row.try_get(8)?;
                Ok(ForecastVsActualRow {
                    forecast_id: row.try_get(0)?,
                    month_ref: row.try_get(1)?,
                    due_date: row.try_get(2)?,
                    description: row.try_get(3)?,
                    account_id: row.try_get(4)?,
                    category_id: row.try_get(5)?,
                    forecast_amount: row.try_get(6)?,
                    actual_amount: if actual_amount.is_zero() {
                        Decimal::ZERO
                    } else {
                        sqlite_real_decimal(actual_amount)
                    },
                    variance: sqlite_real_decimal(variance),
                    status: row.try_get(9)?,
                })
            })
            .collect()
    }

    async fn card_summary(&self, month_ref: Option<&str>) -> Result<Vec<CardSummaryRow>> {
        let client = self.client().await?;
        let rows = client
            .query(
                "
                SELECT
                  month_ref,
                  account_id,
                  total_charges,
                  open_amount,
                  installments_future,
                  transaction_count
                FROM v_card_summary
                WHERE ($1::text IS NULL OR month_ref = $1)
                ORDER BY month_ref DESC, total_charges::text DESC, account_id ASC
                ",
                &[&month_ref],
            )
            .await?;
        rows.into_iter().map(card_summary_row_from_row).collect()
    }

    async fn cards_open_now(&self) -> Result<Vec<CardSummaryRow>> {
        let client = self.client().await?;
        let rows = client
            .query(
                "
                SELECT
                  month_ref,
                  account_id,
                  total_charges,
                  open_amount,
                  installments_future,
                  transaction_count
                FROM v_card_open_now
                ORDER BY account_id ASC
                ",
                &[],
            )
            .await?;
        rows.into_iter().map(card_summary_row_from_row).collect()
    }

    async fn audit_duplicate_transactions(&self) -> Result<Vec<DuplicateTransactionGroup>> {
        let client = self.client().await?;
        let rows = client
            .query(
                "
                SELECT
                  transaction_date,
                  MIN(account_id) AS account_id,
                  amount_cents,
                  LOWER(TRIM(raw_description)) AS norm_desc,
                  COUNT(*) AS n,
                  STRING_AGG(transaction_id, ',') AS ids,
                  STRING_AGG(DISTINCT source, ',') AS sources
                FROM transactions
                GROUP BY transaction_date, COALESCE(account_id, ''), amount_cents, LOWER(TRIM(raw_description))
                HAVING COUNT(*) > 1
                ORDER BY n DESC, ABS(amount_cents) DESC, transaction_date DESC
                ",
                &[],
            )
            .await?;
        rows.into_iter()
            .map(|row| {
                let amount_cents: i32 = row.try_get(2)?;
                let amount_cents = i64::from(amount_cents);
                let ids_raw: String = row.try_get(5)?;
                let sources_raw: Option<String> = row.try_get(6)?;
                Ok(DuplicateTransactionGroup {
                    transaction_date: row.try_get(0)?,
                    account_id: row.try_get(1)?,
                    amount: Decimal::new(amount_cents, 2),
                    description: row.try_get(3)?,
                    count: row.try_get(4)?,
                    transaction_ids: crate::models::split_csv_sorted(&ids_raw),
                    sources: crate::models::split_csv_sorted(&sources_raw.unwrap_or_default()),
                })
            })
            .collect()
    }

    async fn card_closed_transactions(
        &self,
        month_ref: Option<&str>,
    ) -> Result<Vec<CardClosedTransactionRow>> {
        let client = self.client().await?;
        let rows = client
            .query(
                "
                SELECT
                  TO_CHAR(t.transaction_date, 'YYYY-MM') AS month_ref,
                  t.account_id,
                  t.transaction_id,
                  t.transaction_date,
                  t.raw_description,
                  COALESCE(t.description, t.merchant_name, t.raw_description),
                  t.amount,
                  t.category_id,
                  t.payment_status,
                  t.metadata_json
                FROM v_transactions_reportable t
                JOIN accounts a ON a.account_id = t.account_id
                WHERE a.account_type = 'credit'
                  AND NOT (
                    t.amount_cents > 0
                    AND LOWER(t.raw_description) LIKE '%pagamento recebido%'
                  )
                  AND COALESCE(t.category_id, '') NOT IN (
                    SELECT category_id FROM internal_categories
                  )
                  AND (
                    $1::text IS NULL
                    OR TO_CHAR(t.transaction_date, 'YYYY-MM') = $1
                  )
                ORDER BY t.transaction_date DESC, ABS(t.amount_cents) DESC, t.transaction_id ASC
                ",
                &[&month_ref],
            )
            .await?;
        rows.into_iter()
            .map(|row| {
                Ok(CardClosedTransactionRow {
                    month_ref: row.try_get(0)?,
                    account_id: row.try_get(1)?,
                    transaction_id: row.try_get(2)?,
                    transaction_date: row.try_get(3)?,
                    label: row.try_get(4)?,
                    description: row.try_get(5)?,
                    amount: row.try_get(6)?,
                    category_id: row.try_get(7)?,
                    payment_status: row.try_get(8)?,
                    metadata_json: row.try_get(9)?,
                })
            })
            .collect()
    }

    async fn card_reportable_transactions(
        &self,
        month_ref: Option<&str>,
    ) -> Result<Vec<CardClosedTransactionRow>> {
        let client = self.client().await?;
        let rows = client
            .query(
                "
                SELECT
                  TO_CHAR(t.transaction_date, 'YYYY-MM') AS month_ref,
                  t.account_id,
                  t.transaction_id,
                  t.transaction_date,
                  t.display_label,
                  COALESCE(t.description, t.merchant_name, t.raw_description),
                  ABS(t.amount),
                  t.category_id,
                  t.payment_status,
                  t.metadata_json
                FROM v_transactions_reportable t
                JOIN accounts a ON a.account_id = t.account_id
                WHERE a.account_type = 'credit'
                  AND t.amount_cents < 0
                  AND COALESCE(t.category_id, '') NOT IN (
                    SELECT category_id FROM internal_categories
                  )
                  AND (
                    $1::text IS NULL
                    OR TO_CHAR(t.transaction_date, 'YYYY-MM') = $1
                  )
                ORDER BY t.transaction_date DESC, ABS(t.amount_cents) DESC, t.transaction_id ASC
                ",
                &[&month_ref],
            )
            .await?;
        rows.into_iter()
            .map(|row| {
                let amount: Decimal = row.try_get(6)?;
                Ok(CardClosedTransactionRow {
                    month_ref: row.try_get(0)?,
                    account_id: row.try_get(1)?,
                    transaction_id: row.try_get(2)?,
                    transaction_date: row.try_get(3)?,
                    label: row.try_get(4)?,
                    description: row.try_get(5)?,
                    amount: sqlite_real_decimal(amount),
                    category_id: row.try_get(7)?,
                    payment_status: row.try_get(8)?,
                    metadata_json: row.try_get(9)?,
                })
            })
            .collect()
    }

    async fn uncategorized(&self, limit: usize) -> Result<Vec<UncategorizedRow>> {
        let limit = limit as i64;
        let client = self.client().await?;
        let rows = client
            .query(
                "
                SELECT
                  t.transaction_id,
                  t.transaction_date,
                  t.display_label,
                  t.amount,
                  t.account_id,
                  a.label,
                  t.tx_type,
                  t.category_source,
                  t.payment_status,
                  t.source,
                  t.metadata_json
                FROM v_transactions_reportable t
                LEFT JOIN accounts a ON a.account_id = t.account_id
                WHERE t.category_id IS NULL
                   OR t.category_source IN ('unclassified', 'fallback')
                ORDER BY t.transaction_date DESC, ABS(t.amount) DESC, t.transaction_id ASC
                LIMIT $1
                ",
                &[&limit],
            )
            .await?;
        rows.into_iter()
            .map(|row| {
                Ok(UncategorizedRow {
                    transaction_id: row.try_get(0)?,
                    transaction_date: row.try_get(1)?,
                    description: row.try_get(2)?,
                    amount: row.try_get(3)?,
                    account_id: row.try_get(4)?,
                    account_label: row.try_get(5)?,
                    tx_type: row.try_get(6)?,
                    category_source: row.try_get(7)?,
                    payment_status: row.try_get(8)?,
                    source: row.try_get(9)?,
                    metadata_json: row.try_get(10)?,
                })
            })
            .collect()
    }

    async fn count_uncategorized(&self) -> Result<i64> {
        let client = self.client().await?;
        let row = client
            .query_one(
                "
                SELECT COUNT(*)
                FROM v_transactions_reportable
                WHERE category_id IS NULL
                   OR category_source IN ('unclassified', 'fallback')
                ",
                &[],
            )
            .await?;
        Ok(row.try_get(0)?)
    }

    async fn count_rows(&self, table: &str) -> Result<i64> {
        validate_table_name(table)?;
        let client = self.client().await?;
        let sql = format!("SELECT COUNT(*) FROM \"{table}\"");
        let row = client.query_one(&sql, &[]).await?;
        Ok(row.try_get(0)?)
    }

    async fn upsert_category_budget(&self, record: &CategoryBudgetRecord) -> Result<()> {
        let client = self.client().await?;
        let threshold = record.alert_threshold_pct as i32;
        client
            .execute(
                "
                INSERT INTO category_budgets (
                  budget_id, category_id, subcategory_id, month_ref, amount,
                  alert_threshold_pct, actor_id, idempotency_key, created_at, updated_at
                ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
                ON CONFLICT (category_id, COALESCE(subcategory_id, ''), COALESCE(month_ref, '_default')) DO UPDATE SET
                  budget_id = EXCLUDED.budget_id,
                  amount = EXCLUDED.amount,
                  alert_threshold_pct = EXCLUDED.alert_threshold_pct,
                  actor_id = EXCLUDED.actor_id,
                  idempotency_key = EXCLUDED.idempotency_key,
                  updated_at = EXCLUDED.updated_at
                ",
                &[
                    &record.budget_id,
                    &record.category_id,
                    &record.subcategory_id,
                    &record.month_ref,
                    &record.amount,
                    &threshold,
                    &record.actor_id,
                    &record.idempotency_key,
                    &record.created_at,
                    &record.updated_at,
                ],
            )
            .await?;
        Ok(())
    }

    async fn list_category_budgets(
        &self,
        month: Option<&str>,
    ) -> Result<Vec<CategoryBudgetRecord>> {
        let client = self.client().await?;
        let rows = client
            .query(
                "
                SELECT
                  budget_id, category_id, subcategory_id, month_ref,
                  amount, alert_threshold_pct,
                  actor_id, idempotency_key, created_at, updated_at
                FROM category_budgets
                WHERE ($1::text IS NULL OR month_ref = $1 OR month_ref IS NULL)
                ORDER BY category_id ASC, subcategory_id ASC, month_ref ASC
                ",
                &[&month],
            )
            .await?;
        rows.iter().map(category_budget_record_from_row).collect()
    }

    async fn budget_status_for_month(&self, month: &str) -> Result<Vec<BudgetStatusRow>> {
        let client = self.client().await?;
        let spend_rows = client
            .query(
                "
                SELECT category_id, SUM(expenses)
                FROM v_monthly_spend
                WHERE month_ref = $1
                GROUP BY category_id
                ",
                &[&month],
            )
            .await?;
        let mut spend_by_cat = BTreeMap::<String, Decimal>::new();
        for row in spend_rows {
            let category_id: String = row.try_get(0)?;
            let expenses: Decimal = row.try_get(1)?;
            spend_by_cat.insert(category_id, sqlite_real_decimal(expenses));
        }

        let budget_rows = client
            .query(
                "
                SELECT
                  budget_id, category_id, subcategory_id, month_ref,
                  amount, alert_threshold_pct,
                  actor_id, idempotency_key, created_at, updated_at
                FROM category_budgets
                WHERE month_ref = $1 OR month_ref IS NULL
                ORDER BY category_id ASC, subcategory_id ASC,
                         CASE WHEN month_ref IS NOT NULL THEN 0 ELSE 1 END ASC
                ",
                &[&month],
            )
            .await?;
        let records = budget_rows
            .iter()
            .map(category_budget_record_from_row)
            .collect::<Result<Vec<_>>>()?;
        let progress = month_progress(month, Utc::now().date_naive());
        let mut results: Vec<BudgetStatusRow> = effective_budgets(records)
            .into_iter()
            .map(|((category_id, _subcategory_id), record)| {
                let actual = spend_by_cat
                    .get(&category_id)
                    .copied()
                    .unwrap_or(Decimal::ZERO);
                budget_status_row(month, category_id, record, actual, progress)
            })
            .collect();
        results.sort_by(|a, b| a.category_id.cmp(&b.category_id));
        Ok(results)
    }

    async fn transactions_on_date(
        &self,
        date: NaiveDate,
        account_id: &str,
        exclude_id: &str,
    ) -> Result<Vec<crate::enrichment::types::ContextTx>> {
        let client = self.client().await?;
        let rows = client
            .query(
                "
                SELECT
                  raw_description,
                  amount,
                  metadata_json,
                  CASE
                    WHEN (metadata_json -> 'raw' ->> 'order') ~ '^-?[0-9]+$'
                    THEN (metadata_json -> 'raw' ->> 'order')::bigint
                    ELSE NULL
                  END AS pluggy_order
                FROM transactions
                WHERE transaction_date = $1
                  AND account_id = $2
                  AND transaction_id != $3
                ORDER BY pluggy_order ASC NULLS LAST, raw_description ASC
                ",
                &[&date, &account_id, &exclude_id],
            )
            .await?;
        rows.into_iter()
            .map(|row| {
                let metadata_json: Value = row.try_get(2)?;
                let pluggy_category =
                    crate::enrichment::context::extract_pluggy_category(&metadata_json);
                Ok(crate::enrichment::types::ContextTx {
                    description: row.try_get(0)?,
                    amount: row.try_get(1)?,
                    pluggy_category,
                    order: row.try_get(3)?,
                })
            })
            .collect()
    }

    async fn similar_transactions(
        &self,
        keyword: &str,
        exclude_id: &str,
        only_uncategorized: bool,
    ) -> Result<Vec<TransactionRecord>> {
        let pattern = format!("%{}%", keyword.to_ascii_lowercase());
        let client = self.client().await?;
        let rows = client
            .query(
                "
                SELECT
                  transaction_id, account_id, transaction_date, raw_description, description,
                  merchant_name, purpose, amount, tx_type, category_id,
                  category_source, context, classifier_trace, payment_status, source,
                  actor_id, idempotency_key, metadata_json, created_at, updated_at,
                  enrichment_attempted_at
                FROM transactions
                WHERE LOWER(raw_description) LIKE $1
                  AND transaction_id != $2
                  AND (
                    NOT $3::boolean
                    OR category_id IS NULL
                    OR category_source IN ('unclassified', 'fallback', 'pluggy')
                  )
                ORDER BY transaction_date DESC, transaction_id ASC
                ",
                &[&pattern, &exclude_id, &only_uncategorized],
            )
            .await?;
        rows.iter().map(transaction_record_from_row).collect()
    }

    async fn mark_enrichment_attempted(
        &self,
        transaction_id: &str,
        actor_id: &str,
        idempotency_key: &str,
    ) -> Result<()> {
        let client = self.client().await?;
        let now = Utc::now();
        let affected = client
            .execute(
                "
                UPDATE transactions
                SET enrichment_attempted_at = $1
                WHERE transaction_id = $2
                ",
                &[&now, &transaction_id],
            )
            .await?;
        if affected == 0 {
            return Err(anyhow!("Transação {transaction_id} não encontrada"));
        }
        let event_id = uuid::Uuid::now_v7().to_string();
        let entity_type = "transaction";
        let action = "enrich_attempted";
        let diff_json = serde_json::json!({
            "enrichment_attempted_at": now.to_rfc3339(),
        });
        client
            .execute(
                "
                INSERT INTO audit_log (
                  event_id, entity_type, entity_id, action, actor_id,
                  event_timestamp, idempotency_key, diff_json
                ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
                ON CONFLICT DO NOTHING
                ",
                &[
                    &event_id,
                    &entity_type,
                    &transaction_id,
                    &action,
                    &actor_id,
                    &now,
                    &idempotency_key,
                    &diff_json,
                ],
            )
            .await?;
        Ok(())
    }

    async fn find_anatomy_donors(
        &self,
        merchant_name: &str,
        exclude_id: &str,
    ) -> Result<Vec<TransactionRecord>> {
        let normalized = merchant_name.trim().to_lowercase();
        let client = self.client().await?;
        let rows = client
            .query(
                "
                SELECT
                  transaction_id, account_id, transaction_date, raw_description, description,
                  merchant_name, purpose, amount, tx_type, category_id,
                  category_source, context, classifier_trace, payment_status, source,
                  actor_id, idempotency_key, metadata_json, created_at, updated_at,
                  enrichment_attempted_at
                FROM transactions
                WHERE LOWER(TRIM(COALESCE(
                  NULLIF(TRIM(merchant_name), ''),
                  NULLIF(TRIM(raw_description), '')
                ))) = $1
                  AND transaction_id != $2
                  AND (
                    NULLIF(TRIM(COALESCE(description, '')), '') IS NOT NULL
                    OR NULLIF(TRIM(COALESCE(purpose, '')), '') IS NOT NULL
                    OR (
                      NULLIF(TRIM(COALESCE(category_id, '')), '') IS NOT NULL
                      AND category_source IN ('manual', 'enriched:user')
                    )
                  )
                ORDER BY transaction_date DESC
                LIMIT 20
                ",
                &[&normalized, &exclude_id],
            )
            .await?;
        rows.iter().map(transaction_record_from_row).collect()
    }

    async fn replicable_anatomy_candidates(&self, limit: usize) -> Result<Vec<TransactionRecord>> {
        let limit = limit as i64;
        let client = self.client().await?;
        let rows = client
            .query(
                "
                SELECT
                  transaction_id, account_id, transaction_date, raw_description, description,
                  merchant_name, purpose, amount, tx_type, category_id,
                  category_source, context, classifier_trace, payment_status, source,
                  actor_id, idempotency_key, metadata_json, created_at, updated_at,
                  enrichment_attempted_at
                FROM transactions
                WHERE COALESCE(
                  NULLIF(TRIM(merchant_name), ''),
                  NULLIF(TRIM(raw_description), '')
                ) IS NOT NULL
                  AND (
                    description IS NULL OR TRIM(description) = ''
                    OR purpose IS NULL OR TRIM(purpose) = ''
                    OR category_id IS NULL OR TRIM(category_id) = ''
                    OR category_source IN ('unclassified', 'fallback', 'pluggy')
                  )
                ORDER BY transaction_date DESC, ABS(amount_cents) DESC, transaction_id ASC
                LIMIT $1
                ",
                &[&limit],
            )
            .await?;
        rows.iter().map(transaction_record_from_row).collect()
    }
}
