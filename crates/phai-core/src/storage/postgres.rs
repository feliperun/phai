use super::{validate_table_name, FinanceStore, TransactionAnatomyPatch};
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
use chrono::{Datelike, Days, NaiveDate, Utc};
use deadpool_postgres::{Manager, Pool};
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

fn unsupported_method(method: &str) -> anyhow::Error {
    anyhow!("PostgresStore method {method} is not implemented")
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

    async fn upsert_forecasts(&self, _rows: &[ForecastRecord]) -> Result<usize> {
        Err(unsupported_method("upsert_forecasts"))
    }

    async fn upsert_forecast_templates(&self, _rows: &[ForecastTemplateRecord]) -> Result<usize> {
        Err(unsupported_method("upsert_forecast_templates"))
    }

    async fn list_forecast_templates(
        &self,
        _kind: Option<&str>,
        _status: Option<&str>,
    ) -> Result<Vec<ForecastTemplateRecord>> {
        Err(unsupported_method("list_forecast_templates"))
    }

    async fn get_forecast_template(
        &self,
        _template_id: &str,
    ) -> Result<Option<ForecastTemplateRecord>> {
        Err(unsupported_method("get_forecast_template"))
    }

    async fn upcoming_forecasts(
        &self,
        _from: NaiveDate,
        _until: NaiveDate,
    ) -> Result<Vec<ForecastRecord>> {
        Err(unsupported_method("upcoming_forecasts"))
    }

    async fn list_forecasts(
        &self,
        _status: Option<&str>,
        _from: Option<NaiveDate>,
        _until: Option<NaiveDate>,
    ) -> Result<Vec<ForecastRecord>> {
        Err(unsupported_method("list_forecasts"))
    }

    async fn get_forecast(&self, _forecast_id: &str) -> Result<Option<ForecastRecord>> {
        Err(unsupported_method("get_forecast"))
    }

    async fn upsert_plan_scenarios(&self, _rows: &[PlanScenarioRecord]) -> Result<usize> {
        Err(unsupported_method("upsert_plan_scenarios"))
    }

    async fn list_plan_scenarios(&self, _status: Option<&str>) -> Result<Vec<PlanScenarioRecord>> {
        Err(unsupported_method("list_plan_scenarios"))
    }

    async fn get_plan_scenario(&self, _scenario_id: &str) -> Result<Option<PlanScenarioRecord>> {
        Err(unsupported_method("get_plan_scenario"))
    }

    async fn set_plan_scenario_status(
        &self,
        _scenario_id: &str,
        _status: &str,
        _actor_id: &str,
    ) -> Result<()> {
        Err(unsupported_method("set_plan_scenario_status"))
    }

    async fn upsert_plan_changes(&self, _rows: &[PlanChangeRecord]) -> Result<usize> {
        Err(unsupported_method("upsert_plan_changes"))
    }

    async fn list_plan_changes(
        &self,
        _scenario_id: &str,
        _status: Option<&str>,
    ) -> Result<Vec<PlanChangeRecord>> {
        Err(unsupported_method("list_plan_changes"))
    }

    async fn delete_plan_change(&self, _change_id: &str) -> Result<()> {
        Err(unsupported_method("delete_plan_change"))
    }

    async fn delete_plan_scenario(&self, _scenario_id: &str) -> Result<()> {
        Err(unsupported_method("delete_plan_scenario"))
    }

    async fn find_forecast_by_idempotency_key(
        &self,
        _idempotency_key: &str,
    ) -> Result<Option<ForecastRecord>> {
        Err(unsupported_method("find_forecast_by_idempotency_key"))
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
        _split: &TransactionSplitRecord,
        _lines: &[TransactionSplitLineRecord],
        _items: &[ReceiptItemRecord],
    ) -> Result<()> {
        Err(unsupported_method("apply_transaction_split"))
    }

    async fn insert_audit_events(&self, _rows: &[AuditEvent]) -> Result<usize> {
        Err(unsupported_method("insert_audit_events"))
    }

    async fn delete_transaction(&self, _transaction_id: &str) -> Result<()> {
        Err(unsupported_method("delete_transaction"))
    }

    async fn annotate_transaction(
        &self,
        _transaction_id: &str,
        _category_id: Option<&str>,
        _category_source: Option<&str>,
        _classifier_trace: Option<&str>,
        _actor_id: &str,
        _idempotency_key: &str,
    ) -> Result<()> {
        Err(unsupported_method("annotate_transaction"))
    }

    async fn update_transaction_anatomy(
        &self,
        _transaction_id: &str,
        _patch: TransactionAnatomyPatch<'_>,
        _actor_id: &str,
        _idempotency_key: &str,
    ) -> Result<()> {
        Err(unsupported_method("update_transaction_anatomy"))
    }

    async fn set_commitment_tier(
        &self,
        _transaction_id: &str,
        _tier: Option<&str>,
        _actor_id: &str,
        _idempotency_key: &str,
    ) -> Result<()> {
        Err(unsupported_method("set_commitment_tier"))
    }

    async fn commitment_tier_overrides(&self) -> Result<Vec<(String, String)>> {
        Err(unsupported_method("commitment_tier_overrides"))
    }

    async fn find_transactions_by_description(
        &self,
        _query: &str,
        _limit: usize,
    ) -> Result<Vec<TransactionRecord>> {
        Err(unsupported_method("find_transactions_by_description"))
    }

    async fn latest_uncategorized_transactions(
        &self,
        _limit: usize,
    ) -> Result<Vec<TransactionRecord>> {
        Err(unsupported_method("latest_uncategorized_transactions"))
    }

    async fn pending_human_descriptions(&self, _limit: usize) -> Result<Vec<TransactionRecord>> {
        Err(unsupported_method("pending_human_descriptions"))
    }

    async fn pending_merchants(&self, _limit: usize) -> Result<Vec<TransactionRecord>> {
        Err(unsupported_method("pending_merchants"))
    }

    async fn pending_purposes(
        &self,
        _min_abs_amount: Decimal,
        _limit: usize,
    ) -> Result<Vec<TransactionRecord>> {
        Err(unsupported_method("pending_purposes"))
    }

    async fn count_pending_human_descriptions(&self) -> Result<i64> {
        Err(unsupported_method("count_pending_human_descriptions"))
    }

    async fn count_pending_merchants(&self) -> Result<i64> {
        Err(unsupported_method("count_pending_merchants"))
    }

    async fn count_pending_purposes(&self, _min_abs_amount: Decimal) -> Result<i64> {
        Err(unsupported_method("count_pending_purposes"))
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
        _transaction_id: &str,
    ) -> Result<Option<TransactionSplitDetail>> {
        Err(unsupported_method("transaction_split_detail"))
    }

    async fn clear_transaction_split(
        &self,
        _transaction_id: &str,
        _actor_id: &str,
        _idempotency_key: &str,
        _reason: Option<&str>,
    ) -> Result<()> {
        Err(unsupported_method("clear_transaction_split"))
    }

    async fn split_candidates(&self, _since: NaiveDate) -> Result<Vec<SplitCandidateRow>> {
        Err(unsupported_method("split_candidates"))
    }

    async fn item_prices(
        &self,
        _query: &str,
        _since: Option<NaiveDate>,
    ) -> Result<Vec<ItemPriceRow>> {
        Err(unsupported_method("item_prices"))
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

    async fn transactions_with_context(&self, _limit: usize) -> Result<Vec<TransactionContextRow>> {
        Err(unsupported_method("transactions_with_context"))
    }

    async fn count_transactions_with_context(&self) -> Result<i64> {
        Err(unsupported_method("count_transactions_with_context"))
    }

    async fn latest_pluggy_transaction_date(&self) -> Result<Option<NaiveDate>> {
        Err(unsupported_method("latest_pluggy_transaction_date"))
    }

    async fn daily_pulse(&self, _since: NaiveDate) -> Result<Vec<DailyPulseItem>> {
        Err(unsupported_method("daily_pulse"))
    }

    async fn effective_transactions_window(
        &self,
        _account_id: Option<&str>,
        _since: NaiveDate,
        _until: NaiveDate,
    ) -> Result<Vec<TransactionRecord>> {
        Err(unsupported_method("effective_transactions_window"))
    }

    async fn transactions_in_date_range(
        &self,
        _account_id: Option<&str>,
        _from: NaiveDate,
        _to: NaiveDate,
    ) -> Result<Vec<TransactionRecord>> {
        Err(unsupported_method("transactions_in_date_range"))
    }

    async fn monthly_spend(&self, _month_ref: Option<&str>) -> Result<Vec<MonthlySpendRow>> {
        Err(unsupported_method("monthly_spend"))
    }

    async fn cashflow(&self, _months: usize) -> Result<Vec<CashflowRow>> {
        Err(unsupported_method("cashflow"))
    }

    async fn cashflow_month(&self, _month_ref: &str) -> Result<CashflowRow> {
        Err(unsupported_method("cashflow_month"))
    }

    async fn cashflow_reportable(&self) -> Result<Vec<CashflowRow>> {
        Err(unsupported_method("cashflow_reportable"))
    }

    async fn checking_balance_at(&self, _target: NaiveDate) -> Result<Option<CheckingBalance>> {
        Err(unsupported_method("checking_balance_at"))
    }

    async fn forecast_vs_actual(
        &self,
        _month_ref: Option<&str>,
    ) -> Result<Vec<ForecastVsActualRow>> {
        Err(unsupported_method("forecast_vs_actual"))
    }

    async fn card_summary(&self, _month_ref: Option<&str>) -> Result<Vec<CardSummaryRow>> {
        Err(unsupported_method("card_summary"))
    }

    async fn cards_open_now(&self) -> Result<Vec<CardSummaryRow>> {
        Err(unsupported_method("cards_open_now"))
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
        _month_ref: Option<&str>,
    ) -> Result<Vec<CardClosedTransactionRow>> {
        Err(unsupported_method("card_closed_transactions"))
    }

    async fn card_reportable_transactions(
        &self,
        _month_ref: Option<&str>,
    ) -> Result<Vec<CardClosedTransactionRow>> {
        Err(unsupported_method("card_reportable_transactions"))
    }

    async fn uncategorized(&self, _limit: usize) -> Result<Vec<UncategorizedRow>> {
        Err(unsupported_method("uncategorized"))
    }

    async fn count_uncategorized(&self) -> Result<i64> {
        Err(unsupported_method("count_uncategorized"))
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
            spend_by_cat.insert(category_id, expenses);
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
        let mut seen = BTreeMap::<(String, Option<String>), CategoryBudgetRecord>::new();
        for row in budget_rows {
            let record = category_budget_record_from_row(&row)?;
            let key = (record.category_id.clone(), record.subcategory_id.clone());
            match seen.entry(key) {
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

        let today = Utc::now().date_naive();
        let current_month = today.format("%Y-%m").to_string();
        let (day_of_month, days_in_month) = if month == current_month {
            let day = today.day();
            let first_next = if today.month() == 12 {
                NaiveDate::from_ymd_opt(today.year() + 1, 1, 1)
            } else {
                NaiveDate::from_ymd_opt(today.year(), today.month() + 1, 1)
            }
            .unwrap_or(today);
            let last = first_next.checked_sub_days(Days::new(1)).unwrap_or(today);
            (day, last.day())
        } else {
            (0u32, 0u32)
        };

        let mut results = Vec::new();
        for ((cat, _sub), record) in seen {
            let actual = spend_by_cat.get(&cat).copied().unwrap_or(Decimal::ZERO);
            let budget = record.amount;
            let usage_pct = if budget.is_zero() {
                Decimal::ZERO
            } else {
                (actual / budget * Decimal::from(100)).round_dp(2)
            };
            let projected_pct = if month == current_month && day_of_month > 0 {
                let projected = actual / Decimal::from(day_of_month) * Decimal::from(days_in_month);
                if budget.is_zero() {
                    Decimal::ZERO
                } else {
                    (projected / budget * Decimal::from(100)).round_dp(2)
                }
            } else {
                usage_pct
            };
            let alert = usage_pct >= Decimal::from(record.alert_threshold_pct);
            results.push(BudgetStatusRow {
                category_id: cat,
                subcategory_id: record.subcategory_id,
                month_ref: month.to_string(),
                budget_amount: budget,
                actual_amount: actual,
                usage_pct,
                projected_pct,
                alert,
                alert_threshold_pct: record.alert_threshold_pct,
            });
        }
        results.sort_by(|a, b| a.category_id.cmp(&b.category_id));
        Ok(results)
    }

    async fn transactions_on_date(
        &self,
        _date: NaiveDate,
        _account_id: &str,
        _exclude_id: &str,
    ) -> Result<Vec<crate::enrichment::types::ContextTx>> {
        Err(unsupported_method("transactions_on_date"))
    }

    async fn similar_transactions(
        &self,
        _keyword: &str,
        _exclude_id: &str,
        _only_uncategorized: bool,
    ) -> Result<Vec<TransactionRecord>> {
        Err(unsupported_method("similar_transactions"))
    }

    async fn mark_enrichment_attempted(
        &self,
        _transaction_id: &str,
        _actor_id: &str,
        _idempotency_key: &str,
    ) -> Result<()> {
        Err(unsupported_method("mark_enrichment_attempted"))
    }

    async fn find_anatomy_donors(
        &self,
        _merchant_name: &str,
        _exclude_id: &str,
    ) -> Result<Vec<TransactionRecord>> {
        Err(unsupported_method("find_anatomy_donors"))
    }

    async fn replicable_anatomy_candidates(&self, _limit: usize) -> Result<Vec<TransactionRecord>> {
        Err(unsupported_method("replicable_anatomy_candidates"))
    }
}
