//! Shared LocalStore/PostgresStore parity tests.
//!
//! Each behavior is expressed once as a shared async body over `FinanceStore`
//! and executed against both backends: `LocalStore` on a temporary SQLite file
//! and `PostgresStore` on the throwaway PostgreSQL cluster.

use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use phai_core::config::AppConfig;
use phai_core::models::{
    AccountRecord, AccountSnapshotRecord, CategoryRecord, ForecastRecord, ForecastTemplateRecord,
    PlanChangeRecord, PlanScenarioRecord, RuleRecord, TransactionRecord,
};
use phai_core::storage::local::LocalStore;
use phai_core::storage::postgres::PostgresStore;
use phai_core::storage::{validate_table_name, FinanceStore};
use phai_core::test_support::postgres::PostgresCluster;
use rust_decimal::Decimal;
use serde_json::json;
use serial_test::serial;
use std::fs;
use std::path::PathBuf;

fn schema_dir(backend: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("schema")
        .join(backend)
}

async fn apply_schema(store: &dyn FinanceStore, backend: &str) {
    let dir = schema_dir(backend);
    let mut paths: Vec<PathBuf> = fs::read_dir(&dir)
        .unwrap_or_else(|err| panic!("read schema dir {}: {err}", dir.display()))
        .map(|entry| entry.expect("schema entry").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "sql"))
        .collect();
    paths.sort();
    assert!(!paths.is_empty(), "no SQL migrations in {}", dir.display());
    for path in paths {
        let sql = fs::read_to_string(&path)
            .unwrap_or_else(|err| panic!("read {}: {err}", path.display()));
        store
            .apply_sql(&sql)
            .await
            .unwrap_or_else(|err| panic!("apply {}: {err}", path.display()));
    }
}

async fn setup_local() -> (tempfile::TempDir, LocalStore) {
    let dir = tempfile::tempdir().expect("create temp dir for local store");
    let config = AppConfig {
        local_db_path: Some(dir.path().join("phai.db")),
        actor_id: "test".to_string(),
        ..AppConfig::default()
    };
    let store = LocalStore::new(config).expect("create LocalStore");
    apply_schema(&store, "sqlite").await;
    (dir, store)
}

async fn setup_postgres() -> (PostgresCluster, PostgresStore) {
    let cluster = PostgresCluster::start().expect("start throwaway Postgres cluster");
    let store = PostgresStore::new(cluster.url()).expect("create PostgresStore");
    apply_schema(&store, "postgres").await;
    (cluster, store)
}

fn ts(month: u32, day: u32, hour: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, month, day, hour, 0, 0)
        .single()
        .expect("valid timestamp")
}

fn day(year: i32, month: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(year, month, day).expect("valid date")
}

fn account(account_id: &str) -> AccountRecord {
    AccountRecord {
        account_id: account_id.to_string(),
        owner: "owner".to_string(),
        account_type: "checking".to_string(),
        bank: "bank".to_string(),
        label: format!("Conta {account_id}"),
        pluggy_account_id: Some(format!("pluggy-{account_id}")),
        pluggy_item_id: Some("item-1".to_string()),
        status: "active".to_string(),
        actor_id: "actor".to_string(),
        idempotency_key: format!("account:{account_id}"),
        metadata_json: json!({"currency": "BRL"}),
        created_at: ts(1, 1, 10),
        updated_at: ts(1, 1, 10),
    }
}

fn transaction(
    transaction_id: &str,
    source: &str,
    raw_description: &str,
    description: Option<&str>,
    amount: Decimal,
    category_id: Option<&str>,
    category_source: &str,
) -> TransactionRecord {
    TransactionRecord {
        transaction_id: transaction_id.to_string(),
        account_id: Some("acc-1".to_string()),
        transaction_date: NaiveDate::from_ymd_opt(2026, 2, 10).unwrap(),
        raw_description: raw_description.to_string(),
        description: description.map(str::to_string),
        merchant_name: Some("Mercado Exemplo".to_string()),
        purpose: Some("Casa".to_string()),
        amount,
        amount_cents: None,
        tx_type: if amount.is_sign_negative() {
            "debit".to_string()
        } else {
            "credit".to_string()
        },
        category_id: category_id.map(str::to_string),
        category_source: category_source.to_string(),
        context: Some("contexto".to_string()),
        classifier_trace: Some("trace-inicial".to_string()),
        payment_status: "posted".to_string(),
        source: source.to_string(),
        actor_id: "actor".to_string(),
        idempotency_key: format!("{source}:{transaction_id}"),
        metadata_json: json!({"origin": "test"}),
        created_at: ts(2, 10, 12),
        updated_at: ts(2, 10, 12),
        enrichment_attempted_at: None,
    }
}

fn forecast(
    forecast_id: &str,
    due_date: Option<NaiveDate>,
    amount: Decimal,
    status: &str,
) -> ForecastRecord {
    ForecastRecord {
        forecast_id: forecast_id.to_string(),
        due_date,
        description: format!("Forecast {forecast_id}"),
        amount,
        category_id: Some("alimentacao".to_string()),
        account_id: Some("acc-1".to_string()),
        status: status.to_string(),
        recurrence: Some("monthly".to_string()),
        actor_id: "actor".to_string(),
        idempotency_key: format!("forecast:{forecast_id}"),
        metadata_json: json!({"kind": "test"}),
        created_at: ts(1, 1, 9),
        updated_at: ts(1, 1, 9),
        template_id: None,
        realized_transaction_id: None,
        realized_at: None,
    }
}

async fn parity_transactions_upsert_and_dedup(store: &dyn FinanceStore) {
    store.upsert_accounts(&[account("acc-1")]).await.unwrap();

    assert!(validate_table_name("transactions").is_ok());
    assert!(validate_table_name("nao_permitida").is_err());

    store
        .upsert_transactions(&[transaction(
            "tx-1",
            "pluggy",
            "Compra Exemplo",
            None,
            Decimal::new(-11603, 2),
            Some("antiga"),
            "rule",
        )])
        .await
        .unwrap();

    let mut updated = transaction(
        "tx-1",
        "pluggy",
        "",
        Some("Nova descrição"),
        Decimal::new(-12050, 2),
        Some("nova"),
        "rule",
    );
    updated.updated_at = ts(2, 11, 12);
    updated.amount = Decimal::new(-12050, 2);
    updated.classifier_trace = Some("trace-novo".to_string());

    store.upsert_transactions(&[updated]).await.unwrap();

    let stored = store.transaction_by_id("tx-1").await.unwrap().unwrap();
    assert_eq!(stored.raw_description, "Compra Exemplo");
    assert_eq!(stored.description.as_deref(), Some("Nova descrição"));
    assert_eq!(stored.amount, Decimal::new(-12050, 2));
    assert_eq!(stored.category_id.as_deref(), Some("nova"));
    assert_eq!(stored.category_source, "rule");
    assert_eq!(stored.classifier_trace.as_deref(), Some("trace-novo"));

    store
        .upsert_transactions(&[transaction(
            "manual-1",
            "manual",
            "Lançamento manual",
            None,
            Decimal::new(-5000, 2),
            Some("manual-cat"),
            "manual",
        )])
        .await
        .unwrap();
    let mut manual_update = transaction(
        "manual-1",
        "manual",
        "Lançamento manual",
        None,
        Decimal::new(-6000, 2),
        Some("outra"),
        "rule",
    );
    manual_update.classifier_trace = Some("novo-trace".to_string());
    store.upsert_transactions(&[manual_update]).await.unwrap();

    let manual = store.transaction_by_id("manual-1").await.unwrap().unwrap();
    assert_eq!(manual.amount, Decimal::new(-6000, 2));
    assert_eq!(manual.category_id.as_deref(), Some("manual-cat"));
    assert_eq!(manual.category_source, "manual");
    assert_eq!(manual.classifier_trace.as_deref(), Some("trace-inicial"));

    let mut dup_a = transaction(
        "dup-a",
        "pluggy",
        "Compra Duplicada",
        None,
        Decimal::new(-11603, 2),
        None,
        "unclassified",
    );
    dup_a.transaction_date = NaiveDate::from_ymd_opt(2026, 3, 4).unwrap();
    let mut dup_b = dup_a.clone();
    dup_b.transaction_id = "dup-b".to_string();
    dup_b.source = "ofx".to_string();
    dup_b.idempotency_key = "ofx:dup-b".to_string();
    let mut solo = dup_a.clone();
    solo.transaction_id = "solo".to_string();
    solo.raw_description = "Compra Única".to_string();
    solo.amount = Decimal::new(-5500, 2);
    solo.idempotency_key = "pluggy:solo".to_string();

    store
        .upsert_transactions(&[dup_a, dup_b, solo])
        .await
        .unwrap();

    let groups = store.audit_duplicate_transactions().await.unwrap();
    assert_eq!(groups.len(), 1);
    let group = &groups[0];
    assert_eq!(group.count, 2);
    assert_eq!(group.transaction_ids, vec!["dup-a", "dup-b"]);
    assert_eq!(group.sources, vec!["ofx", "pluggy"]);
    assert_eq!(group.amount, Decimal::new(-11603, 2));
    assert_eq!(group.description, "compra duplicada");
    assert_eq!(
        group.transaction_date,
        NaiveDate::from_ymd_opt(2026, 3, 4).unwrap()
    );
    assert_eq!(group.account_id.as_deref(), Some("acc-1"));

    let existing = store
        .existing_transaction_ids(&[
            "tx-1".to_string(),
            "missing".to_string(),
            "manual-1".to_string(),
        ])
        .await
        .unwrap();
    assert_eq!(
        existing,
        ["manual-1", "tx-1"]
            .into_iter()
            .map(str::to_string)
            .collect()
    );
    assert_eq!(store.count_rows("transactions").await.unwrap(), 5);
}

async fn parity_snapshots(store: &dyn FinanceStore) {
    let created = store
        .upsert_accounts(&[account("acc-snap"), account("acc-snap-2")])
        .await
        .unwrap();
    assert_eq!(created, 2);

    let mut renamed = account("acc-snap");
    renamed.label = "Conta renomeada".to_string();
    renamed.updated_at = ts(1, 2, 10);
    store.upsert_accounts(&[renamed]).await.unwrap();

    let accounts = store.get_accounts().await.unwrap();
    assert_eq!(accounts.len(), 2);
    assert_eq!(accounts[0].account_id, "acc-snap");
    assert_eq!(accounts[0].label, "Conta renomeada");

    let snapshots = vec![
        AccountSnapshotRecord {
            snapshot_id: "snap-1".to_string(),
            account_id: "acc-snap".to_string(),
            snapshot_date: NaiveDate::from_ymd_opt(2026, 1, 31).unwrap(),
            balance: Some(Decimal::new(10000, 2)),
            credit_limit: Some(Decimal::new(100000, 2)),
            currency_code: Some("BRL".to_string()),
            source: "pluggy".to_string(),
            actor_id: "actor".to_string(),
            idempotency_key: "snap-1".to_string(),
            metadata_json: json!({"kind": "snapshot"}),
            created_at: ts(2, 1, 10),
        },
        AccountSnapshotRecord {
            snapshot_id: "snap-2".to_string(),
            account_id: "acc-snap".to_string(),
            snapshot_date: NaiveDate::from_ymd_opt(2026, 2, 28).unwrap(),
            balance: Some(Decimal::new(15000, 2)),
            credit_limit: None,
            currency_code: Some("BRL".to_string()),
            source: "pluggy".to_string(),
            actor_id: "actor".to_string(),
            idempotency_key: "snap-2".to_string(),
            metadata_json: json!({}),
            created_at: ts(3, 1, 10),
        },
        AccountSnapshotRecord {
            snapshot_id: "snap-3".to_string(),
            account_id: "acc-snap".to_string(),
            snapshot_date: NaiveDate::from_ymd_opt(2026, 2, 28).unwrap(),
            balance: Some(Decimal::new(15500, 2)),
            credit_limit: None,
            currency_code: Some("BRL".to_string()),
            source: "manual".to_string(),
            actor_id: "actor".to_string(),
            idempotency_key: "snap-3".to_string(),
            metadata_json: json!({}),
            created_at: ts(3, 2, 10),
        },
        AccountSnapshotRecord {
            snapshot_id: "snap-other".to_string(),
            account_id: "acc-snap-2".to_string(),
            snapshot_date: NaiveDate::from_ymd_opt(2026, 1, 15).unwrap(),
            balance: Some(Decimal::new(9999, 2)),
            credit_limit: None,
            currency_code: Some("BRL".to_string()),
            source: "pluggy".to_string(),
            actor_id: "actor".to_string(),
            idempotency_key: "snap-other".to_string(),
            metadata_json: json!({}),
            created_at: ts(1, 16, 10),
        },
    ];
    assert_eq!(store.insert_account_snapshots(&snapshots).await.unwrap(), 4);

    // Duplicate idempotency key is ignored instead of overwriting history.
    let duplicate = AccountSnapshotRecord {
        snapshot_id: "snap-duplicate".to_string(),
        idempotency_key: "snap-1".to_string(),
        ..snapshots[0].clone()
    };
    assert_eq!(
        store.insert_account_snapshots(&[duplicate]).await.unwrap(),
        1
    );

    let latest = store.latest_account_snapshots().await.unwrap();
    assert_eq!(latest.len(), 2);
    assert_eq!(latest[0].account_id, "acc-snap");
    assert_eq!(latest[0].snapshot_id, "snap-3");
    assert_eq!(latest[0].balance, Some(Decimal::new(15500, 2)));
    assert_eq!(latest[0].credit_limit, None);
    assert_eq!(latest[0].metadata_json, json!({}));
    assert_eq!(latest[1].account_id, "acc-snap-2");
    assert_eq!(latest[1].snapshot_id, "snap-other");
    assert_eq!(latest[1].balance, Some(Decimal::new(9999, 2)));
}

async fn parity_rules(store: &dyn FinanceStore) {
    let created = ts(1, 5, 9);
    let updated = ts(2, 5, 9);
    store
        .upsert_rules(&[
            RuleRecord {
                rule_id: "rule-b".to_string(),
                body: "{\"when\":\"b\"}".to_string(),
                status: "inactive".to_string(),
                actor_id: "actor".to_string(),
                idempotency_key: "rule-b-1".to_string(),
                created_at: created,
                updated_at: created,
            },
            RuleRecord {
                rule_id: "rule-a".to_string(),
                body: "{\"when\":\"a\"}".to_string(),
                status: "Active".to_string(),
                actor_id: "actor".to_string(),
                idempotency_key: "rule-a-1".to_string(),
                created_at: created,
                updated_at: created,
            },
        ])
        .await
        .unwrap();

    let all = store.all_rules().await.unwrap();
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].rule_id, "rule-a");
    assert_eq!(all[1].rule_id, "rule-b");

    let active = store.active_rules().await.unwrap();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].rule_id, "rule-a");

    store
        .upsert_rules(&[RuleRecord {
            rule_id: "rule-b".to_string(),
            body: "{\"when\":\"b2\"}".to_string(),
            status: "active".to_string(),
            actor_id: "actor-2".to_string(),
            idempotency_key: "rule-b-2".to_string(),
            created_at: ts(3, 5, 9),
            updated_at: updated,
        }])
        .await
        .unwrap();

    let all = store.all_rules().await.unwrap();
    assert_eq!(all.len(), 2);
    assert_eq!(all[1].body, "{\"when\":\"b2\"}");
    assert_eq!(all[1].status, "active");
    assert_eq!(all[1].created_at, created);
    assert_eq!(all[1].updated_at, updated);

    let active = store.active_rules().await.unwrap();
    assert_eq!(
        active
            .iter()
            .map(|rule| rule.rule_id.as_str())
            .collect::<Vec<_>>(),
        vec!["rule-a", "rule-b"]
    );
}

async fn parity_categories(store: &dyn FinanceStore) {
    store
        .upsert_categories(&[
            CategoryRecord {
                category_id: "cat-b".to_string(),
                name: "Zebra".to_string(),
                parent_category_id: None,
                metadata_json: json!({}),
                actor_id: "actor".to_string(),
                updated_at: ts(1, 1, 10),
            },
            CategoryRecord {
                category_id: "cat-a".to_string(),
                name: "Alimentação".to_string(),
                parent_category_id: None,
                metadata_json: json!({"color": "green"}),
                actor_id: "actor".to_string(),
                updated_at: ts(1, 1, 10),
            },
        ])
        .await
        .unwrap();
    store
        .upsert_categories(&[
            CategoryRecord {
                category_id: "cat-child".to_string(),
                name: "Restaurante".to_string(),
                parent_category_id: Some("cat-a".to_string()),
                metadata_json: json!({"icon": "fork"}),
                actor_id: "actor".to_string(),
                updated_at: ts(1, 2, 10),
            },
            CategoryRecord {
                category_id: "cat-a".to_string(),
                name: "Alimentação".to_string(),
                parent_category_id: None,
                metadata_json: json!({"color": "blue"}),
                actor_id: "actor-2".to_string(),
                updated_at: ts(1, 3, 10),
            },
        ])
        .await
        .unwrap();

    let categories = store.get_categories().await.unwrap();
    assert_eq!(
        categories
            .iter()
            .map(|category| category.category_id.as_str())
            .collect::<Vec<_>>(),
        vec![
            "cat-a",
            "cat-child",
            "_revisar",
            "assinaturas:streaming",
            "cat-b",
        ]
    );
    assert_eq!(categories[0].metadata_json, json!({"color": "blue"}));
    assert_eq!(categories[0].actor_id, "actor-2");
    assert_eq!(categories[1].parent_category_id.as_deref(), Some("cat-a"));

    let all_ids = store.list_all_category_ids().await.unwrap();
    assert!(all_ids.contains("cat-a"));
    assert!(all_ids.contains("cat-b"));
    assert!(all_ids.contains("cat-child"));

    let internal = store.internal_categories().await.unwrap();
    assert!(internal.contains("credit-card-payment"));
    assert!(internal.contains("transfer-internal"));
}

async fn parity_forecasts_and_templates(store: &dyn FinanceStore) {
    let f1 = forecast(
        "f1",
        Some(day(2026, 3, 10)),
        Decimal::new(-10050, 2),
        "ativo",
    );
    let f2 = forecast(
        "f2",
        Some(day(2026, 3, 5)),
        Decimal::new(-20000, 2),
        "ativo",
    );
    let f3 = forecast(
        "f3",
        Some(day(2026, 3, 20)),
        Decimal::new(-5000, 2),
        "pausado",
    );
    assert_eq!(
        store
            .upsert_forecasts(&[f1.clone(), f2.clone(), f3.clone()])
            .await
            .unwrap(),
        3
    );

    let upcoming = store
        .upcoming_forecasts(day(2026, 3, 1), day(2026, 3, 31))
        .await
        .unwrap();
    assert_eq!(
        upcoming
            .iter()
            .map(|row| row.forecast_id.as_str())
            .collect::<Vec<_>>(),
        vec!["f2", "f1"]
    );

    let all = store.list_forecasts(None, None, None).await.unwrap();
    assert_eq!(
        all.iter()
            .map(|row| row.forecast_id.as_str())
            .collect::<Vec<_>>(),
        vec!["f2", "f1", "f3"]
    );

    let paused = store
        .list_forecasts(Some("pausado"), None, None)
        .await
        .unwrap();
    assert_eq!(paused.len(), 1);
    assert_eq!(paused[0].forecast_id, "f3");

    let window = store
        .list_forecasts(Some("ativo"), Some(day(2026, 3, 6)), Some(day(2026, 3, 31)))
        .await
        .unwrap();
    assert_eq!(
        window
            .iter()
            .map(|row| row.forecast_id.as_str())
            .collect::<Vec<_>>(),
        vec!["f1"]
    );

    let fetched = store.get_forecast("f1").await.unwrap().unwrap();
    assert_eq!(fetched.amount, Decimal::new(-10050, 2));
    assert_eq!(fetched.due_date, Some(day(2026, 3, 10)));
    assert_eq!(fetched.metadata_json, json!({"kind": "test"}));
    assert!(store.get_forecast("missing").await.unwrap().is_none());

    let found = store
        .find_forecast_by_idempotency_key("forecast:f2")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(found.forecast_id, "f2");
    assert!(store
        .find_forecast_by_idempotency_key("missing-key")
        .await
        .unwrap()
        .is_none());

    let mut updated = f1.clone();
    updated.description = "Aluguel atualizado".to_string();
    updated.amount = Decimal::new(-12500, 2);
    updated.template_id = Some("tpl-1".to_string());
    updated.realized_transaction_id = Some("tx-real".to_string());
    updated.realized_at = Some(ts(3, 11, 10));
    updated.updated_at = ts(3, 12, 10);
    updated.metadata_json = json!({"updated": true});
    store.upsert_forecasts(&[updated]).await.unwrap();

    let fetched = store.get_forecast("f1").await.unwrap().unwrap();
    assert_eq!(fetched.description, "Aluguel atualizado");
    assert_eq!(fetched.amount, Decimal::new(-12500, 2));
    assert_eq!(fetched.template_id.as_deref(), Some("tpl-1"));
    assert_eq!(fetched.realized_transaction_id.as_deref(), Some("tx-real"));
    assert_eq!(fetched.realized_at, Some(ts(3, 11, 10)));
    assert_eq!(fetched.created_at, f1.created_at);
    assert_eq!(fetched.updated_at, ts(3, 12, 10));
    assert_eq!(fetched.metadata_json, json!({"updated": true}));

    let tpl1 = ForecastTemplateRecord {
        template_id: "tpl-1".to_string(),
        kind: "fixed".to_string(),
        description: "Aluguel".to_string(),
        merchant_pattern: Some("imobiliaria".to_string()),
        category_id: Some("moradia".to_string()),
        account_id: Some("acc-1".to_string()),
        amount: Decimal::new(-100000, 2),
        amount_lower: Some(Decimal::new(-120000, 2)),
        amount_upper: Some(Decimal::new(-90000, 2)),
        cadence: "monthly".to_string(),
        next_due_day: Some(10),
        start_date: day(2026, 1, 1),
        end_date: Some(day(2026, 12, 31)),
        remaining_count: Some(12),
        source: "manual".to_string(),
        confidence: Some(0.5),
        status: "ativo".to_string(),
        metadata_json: json!({"tpl": 1}),
        actor_id: "actor".to_string(),
        idempotency_key: "tpl-1-key".to_string(),
        created_at: ts(1, 1, 9),
        updated_at: ts(1, 1, 9),
    };
    let mut tpl2 = tpl1.clone();
    tpl2.template_id = "tpl-2".to_string();
    tpl2.kind = "installment".to_string();
    tpl2.description = "Parcela".to_string();
    tpl2.idempotency_key = "tpl-2-key".to_string();
    tpl2.status = "pausado".to_string();
    tpl2.created_at = ts(1, 2, 9);
    tpl2.updated_at = ts(1, 2, 9);
    assert_eq!(
        store
            .upsert_forecast_templates(&[tpl1.clone(), tpl2.clone()])
            .await
            .unwrap(),
        2
    );

    let got = store.get_forecast_template("tpl-1").await.unwrap().unwrap();
    assert_eq!(got.template_id, "tpl-1");
    assert_eq!(got.amount, Decimal::new(-100000, 2));
    assert_eq!(got.amount_lower, Some(Decimal::new(-120000, 2)));
    assert_eq!(got.amount_upper, Some(Decimal::new(-90000, 2)));
    assert_eq!(got.next_due_day, Some(10));
    assert_eq!(got.start_date, day(2026, 1, 1));
    assert_eq!(got.end_date, Some(day(2026, 12, 31)));
    assert_eq!(got.remaining_count, Some(12));
    assert_eq!(got.confidence, Some(0.5));
    assert_eq!(got.metadata_json, json!({"tpl": 1}));
    assert!(store
        .get_forecast_template("missing")
        .await
        .unwrap()
        .is_none());

    let templates = store.list_forecast_templates(None, None).await.unwrap();
    assert_eq!(
        templates
            .iter()
            .map(|row| row.template_id.as_str())
            .collect::<Vec<_>>(),
        vec!["tpl-2", "tpl-1"]
    );
    let fixed = store
        .list_forecast_templates(Some("fixed"), None)
        .await
        .unwrap();
    assert_eq!(fixed.len(), 1);
    assert_eq!(fixed[0].template_id, "tpl-1");
    let paused = store
        .list_forecast_templates(None, Some("pausado"))
        .await
        .unwrap();
    assert_eq!(paused.len(), 1);
    assert_eq!(paused[0].template_id, "tpl-2");
    assert!(store
        .list_forecast_templates(Some("fixed"), Some("pausado"))
        .await
        .unwrap()
        .is_empty());

    let mut tpl1_updated = tpl1.clone();
    tpl1_updated.amount = Decimal::new(-110000, 2);
    tpl1_updated.status = "pausado".to_string();
    tpl1_updated.updated_at = ts(1, 3, 9);
    store
        .upsert_forecast_templates(&[tpl1_updated])
        .await
        .unwrap();
    let got = store.get_forecast_template("tpl-1").await.unwrap().unwrap();
    assert_eq!(got.amount, Decimal::new(-110000, 2));
    assert_eq!(got.status, "pausado");
    assert_eq!(got.created_at, tpl1.created_at);
    assert_eq!(got.updated_at, ts(1, 3, 9));
}

async fn parity_plan_scenarios_and_changes(store: &dyn FinanceStore) {
    let s1 = PlanScenarioRecord {
        scenario_id: "scenario-1".to_string(),
        name: "Cenário 1".to_string(),
        description: Some("descrição".to_string()),
        status: "ativo".to_string(),
        promoted_at: None,
        metadata_json: json!({"v": 1}),
        actor_id: "actor".to_string(),
        idempotency_key: "scenario-1-key".to_string(),
        created_at: ts(1, 1, 9),
        updated_at: ts(1, 1, 9),
    };
    let mut s2 = s1.clone();
    s2.scenario_id = "scenario-2".to_string();
    s2.name = "Cenário 2".to_string();
    s2.status = "arquivado".to_string();
    s2.idempotency_key = "scenario-2-key".to_string();
    s2.created_at = ts(1, 2, 9);
    s2.updated_at = ts(1, 2, 9);
    let mut s3 = s1.clone();
    s3.scenario_id = "scenario-3".to_string();
    s3.name = "Cenário 3".to_string();
    s3.status = "arquivado".to_string();
    s3.idempotency_key = "scenario-3-key".to_string();
    s3.created_at = ts(1, 1, 9) + chrono::Duration::milliseconds(500);
    s3.updated_at = ts(1, 1, 9) + chrono::Duration::milliseconds(500);
    assert_eq!(
        store
            .upsert_plan_scenarios(&[s1.clone(), s2.clone(), s3.clone()])
            .await
            .unwrap(),
        3
    );

    let all = store.list_plan_scenarios(None).await.unwrap();
    assert_eq!(
        all.iter()
            .map(|row| row.scenario_id.as_str())
            .collect::<Vec<_>>(),
        vec!["scenario-2", "scenario-3", "scenario-1"]
    );
    let active = store.list_plan_scenarios(Some("ativo")).await.unwrap();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].scenario_id, "scenario-1");
    assert_eq!(active[0].metadata_json, json!({"v": 1}));

    let fetched = store
        .get_plan_scenario("scenario-1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(fetched.name, "Cenário 1");
    assert_eq!(fetched.description.as_deref(), Some("descrição"));
    assert!(store.get_plan_scenario("missing").await.unwrap().is_none());

    let c1 = PlanChangeRecord {
        change_id: "change-1".to_string(),
        scenario_id: "scenario-1".to_string(),
        kind: "adjust_amount".to_string(),
        target_forecast_id: Some("f1".to_string()),
        target_template_id: None,
        month: None,
        effective_from: None,
        amount: Some(Decimal::new(-15000, 2)),
        months_count: None,
        description: Some("Ajuste".to_string()),
        category_id: Some("alimentacao".to_string()),
        account_id: Some("acc-1".to_string()),
        status: "ativo".to_string(),
        payload_json: json!({"x": 1}),
        actor_id: "actor".to_string(),
        idempotency_key: "change-1-key".to_string(),
        created_at: ts(1, 1, 9),
        updated_at: ts(1, 1, 9),
    };
    let mut c2 = c1.clone();
    c2.change_id = "change-2".to_string();
    c2.kind = "hypothetical_installment".to_string();
    c2.target_forecast_id = None;
    c2.month = Some("2026-05".to_string());
    c2.effective_from = Some("2026-05".to_string());
    c2.amount = Some(Decimal::new(-30000, 2));
    c2.months_count = Some(3);
    c2.status = "aplicado".to_string();
    c2.idempotency_key = "change-2-key".to_string();
    c2.created_at = ts(1, 2, 9);
    c2.updated_at = ts(1, 2, 9);
    assert_eq!(
        store
            .upsert_plan_changes(&[c1.clone(), c2.clone()])
            .await
            .unwrap(),
        2
    );

    let changes = store.list_plan_changes("scenario-1", None).await.unwrap();
    assert_eq!(
        changes
            .iter()
            .map(|row| row.change_id.as_str())
            .collect::<Vec<_>>(),
        vec!["change-1", "change-2"]
    );
    let applied = store
        .list_plan_changes("scenario-1", Some("aplicado"))
        .await
        .unwrap();
    assert_eq!(applied.len(), 1);
    assert_eq!(applied[0].change_id, "change-2");
    assert_eq!(applied[0].month.as_deref(), Some("2026-05"));
    assert_eq!(applied[0].months_count, Some(3));
    assert_eq!(applied[0].payload_json, json!({"x": 1}));
    assert!(store
        .list_plan_changes("scenario-2", None)
        .await
        .unwrap()
        .is_empty());

    let mut c1_updated = c1.clone();
    c1_updated.amount = Some(Decimal::new(-20000, 2));
    c1_updated.updated_at = ts(1, 3, 9);
    store.upsert_plan_changes(&[c1_updated]).await.unwrap();
    let changes = store.list_plan_changes("scenario-1", None).await.unwrap();
    assert_eq!(changes[0].amount, Some(Decimal::new(-20000, 2)));
    assert_eq!(changes[0].created_at, c1.created_at);
    assert_eq!(changes[0].updated_at, ts(1, 3, 9));

    store
        .set_plan_scenario_status("scenario-1", "promovido", "actor-2")
        .await
        .unwrap();
    let promoted = store
        .get_plan_scenario("scenario-1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(promoted.status, "promovido");
    assert!(promoted.promoted_at.is_some());
    assert_eq!(promoted.actor_id, "actor-2");
    assert!(store
        .set_plan_scenario_status("missing", "ativo", "actor")
        .await
        .is_err());

    store.delete_plan_change("change-2").await.unwrap();
    let changes = store.list_plan_changes("scenario-1", None).await.unwrap();
    assert_eq!(
        changes
            .iter()
            .map(|row| row.change_id.as_str())
            .collect::<Vec<_>>(),
        vec!["change-1"]
    );

    store.delete_plan_scenario("scenario-1").await.unwrap();
    assert!(store
        .get_plan_scenario("scenario-1")
        .await
        .unwrap()
        .is_none());
    assert!(store
        .list_plan_changes("scenario-1", None)
        .await
        .unwrap()
        .is_empty());
    assert!(store
        .get_plan_scenario("scenario-2")
        .await
        .unwrap()
        .is_some());
}

async fn parity_migrations_bookkeeping(store: &dyn FinanceStore) {
    assert!(store.applied_migrations().await.unwrap().is_empty());
    store.apply_sql("SELECT 1").await.unwrap();
    store.record_migration("001_initial").await.unwrap();
    store.record_migration("001_initial").await.unwrap();
    store
        .record_migration("043_reportable_ofx_day_shift")
        .await
        .unwrap();

    let applied = store.applied_migrations().await.unwrap();
    assert_eq!(applied.len(), 2);
    assert!(applied.contains("001_initial"));
    assert!(applied.contains("043_reportable_ofx_day_shift"));
}

#[tokio::test(flavor = "current_thread")]
async fn store_parity_transactions_upsert_and_dedup_local() {
    let (_dir, store) = setup_local().await;
    parity_transactions_upsert_and_dedup(&store).await;
}

#[tokio::test(flavor = "current_thread")]
#[serial]
async fn store_parity_transactions_upsert_and_dedup_postgres() {
    let (_cluster, store) = setup_postgres().await;
    parity_transactions_upsert_and_dedup(&store).await;
}

#[tokio::test(flavor = "current_thread")]
async fn store_parity_snapshots_local() {
    let (_dir, store) = setup_local().await;
    parity_snapshots(&store).await;
}

#[tokio::test(flavor = "current_thread")]
#[serial]
async fn store_parity_snapshots_postgres() {
    let (_cluster, store) = setup_postgres().await;
    parity_snapshots(&store).await;
}

#[tokio::test(flavor = "current_thread")]
async fn store_parity_rules_local() {
    let (_dir, store) = setup_local().await;
    parity_rules(&store).await;
}

#[tokio::test(flavor = "current_thread")]
#[serial]
async fn store_parity_rules_postgres() {
    let (_cluster, store) = setup_postgres().await;
    parity_rules(&store).await;
}

#[tokio::test(flavor = "current_thread")]
async fn store_parity_categories_local() {
    let (_dir, store) = setup_local().await;
    parity_categories(&store).await;
}

#[tokio::test(flavor = "current_thread")]
#[serial]
async fn store_parity_categories_postgres() {
    let (_cluster, store) = setup_postgres().await;
    parity_categories(&store).await;
}

#[tokio::test(flavor = "current_thread")]
async fn store_parity_forecasts_and_templates_local() {
    let (_dir, store) = setup_local().await;
    parity_forecasts_and_templates(&store).await;
}

#[tokio::test(flavor = "current_thread")]
#[serial]
async fn store_parity_forecasts_and_templates_postgres() {
    let (_cluster, store) = setup_postgres().await;
    parity_forecasts_and_templates(&store).await;
}

#[tokio::test(flavor = "current_thread")]
async fn store_parity_plan_scenarios_and_changes_local() {
    let (_dir, store) = setup_local().await;
    parity_plan_scenarios_and_changes(&store).await;
}

#[tokio::test(flavor = "current_thread")]
#[serial]
async fn store_parity_plan_scenarios_and_changes_postgres() {
    let (_cluster, store) = setup_postgres().await;
    parity_plan_scenarios_and_changes(&store).await;
}

#[tokio::test(flavor = "current_thread")]
async fn store_parity_migrations_bookkeeping_local() {
    let (_dir, store) = setup_local().await;
    parity_migrations_bookkeeping(&store).await;
}

#[tokio::test(flavor = "current_thread")]
#[serial]
async fn store_parity_migrations_bookkeeping_postgres() {
    let (_cluster, store) = setup_postgres().await;
    parity_migrations_bookkeeping(&store).await;
}
