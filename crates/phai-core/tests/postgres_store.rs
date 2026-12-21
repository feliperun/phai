use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use phai_core::enrichment::types::CnpjInfo;
use phai_core::models::{
    AccountRecord, AccountSnapshotRecord, AuditEvent, CategoryBudgetRecord, CategoryRecord,
    ForecastRecord, ForecastTemplateRecord, PlanChangeRecord, PlanScenarioRecord, RuleRecord,
    TransactionRecord,
};
use phai_core::splits::{build_split_records, validate_split_payload, SplitPayload};
use phai_core::storage::postgres::PostgresStore;
use phai_core::storage::{validate_table_name, FinanceStore, TransactionAnatomyPatch};
use phai_core::test_support::postgres::PostgresCluster;
use rust_decimal::Decimal;
use serde_json::json;
use serial_test::serial;
use std::fs;
use std::path::PathBuf;

fn schema_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("schema")
        .join("postgres")
}

async fn apply_schema(store: &PostgresStore) {
    let dir = schema_dir();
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

async fn setup() -> (PostgresCluster, PostgresStore) {
    let cluster = PostgresCluster::start().expect("start throwaway Postgres cluster");
    let store = PostgresStore::new(cluster.url()).expect("create PostgresStore");
    apply_schema(&store).await;
    (cluster, store)
}

fn ts(month: u32, day: u32, hour: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, month, day, hour, 0, 0)
        .single()
        .expect("valid timestamp")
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

#[tokio::test(flavor = "current_thread")]
#[serial]
async fn postgres_store_transactions_upsert_and_dedup() {
    let (_cluster, store) = setup().await;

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

#[tokio::test(flavor = "current_thread")]
#[serial]
async fn postgres_store_snapshots() {
    let (_cluster, store) = setup().await;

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

#[tokio::test(flavor = "current_thread")]
#[serial]
async fn postgres_store_rules() {
    let (_cluster, store) = setup().await;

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

#[tokio::test(flavor = "current_thread")]
#[serial]
async fn postgres_store_categories() {
    let (_cluster, store) = setup().await;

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

#[tokio::test(flavor = "current_thread")]
#[serial]
async fn postgres_store_budgets() {
    let (_cluster, store) = setup().await;

    let default_budget = CategoryBudgetRecord {
        budget_id: "budget-default".to_string(),
        category_id: "alimentacao".to_string(),
        subcategory_id: None,
        month_ref: None,
        amount: Decimal::new(20000, 2),
        alert_threshold_pct: 80,
        actor_id: "actor".to_string(),
        idempotency_key: "budget-default-1".to_string(),
        created_at: ts(1, 1, 10),
        updated_at: ts(1, 1, 10),
    };
    store.upsert_category_budget(&default_budget).await.unwrap();

    let replacement_default = CategoryBudgetRecord {
        budget_id: "budget-default-2".to_string(),
        amount: Decimal::new(25000, 2),
        idempotency_key: "budget-default-2".to_string(),
        updated_at: ts(1, 2, 10),
        ..default_budget.clone()
    };
    store
        .upsert_category_budget(&replacement_default)
        .await
        .unwrap();

    let month_budget = CategoryBudgetRecord {
        budget_id: "budget-month".to_string(),
        category_id: "alimentacao".to_string(),
        subcategory_id: None,
        month_ref: Some("2026-01".to_string()),
        amount: Decimal::new(10000, 2),
        alert_threshold_pct: 80,
        actor_id: "actor".to_string(),
        idempotency_key: "budget-month".to_string(),
        created_at: ts(1, 1, 10),
        updated_at: ts(1, 1, 10),
    };
    store.upsert_category_budget(&month_budget).await.unwrap();

    let transport_budget = CategoryBudgetRecord {
        budget_id: "budget-transport".to_string(),
        category_id: "transporte".to_string(),
        subcategory_id: None,
        month_ref: None,
        amount: Decimal::new(5000, 2),
        alert_threshold_pct: 50,
        actor_id: "actor".to_string(),
        idempotency_key: "budget-transport".to_string(),
        created_at: ts(1, 1, 10),
        updated_at: ts(1, 1, 10),
    };
    store
        .upsert_category_budget(&transport_budget)
        .await
        .unwrap();

    let all_budgets = store.list_category_budgets(None).await.unwrap();
    assert_eq!(all_budgets.len(), 3);
    let default_row = all_budgets
        .iter()
        .find(|row| row.category_id == "alimentacao" && row.month_ref.is_none())
        .expect("default budget");
    assert_eq!(default_row.budget_id, "budget-default-2");
    assert_eq!(default_row.amount, Decimal::new(25000, 2));

    let january_budgets = store.list_category_budgets(Some("2026-01")).await.unwrap();
    assert_eq!(january_budgets.len(), 3);
    assert!(january_budgets
        .iter()
        .any(|row| row.month_ref.as_deref() == Some("2026-01")));

    let mut spend = transaction(
        "tx-budget",
        "manual",
        "Mercado",
        Some("Mercado"),
        Decimal::new(-12000, 2),
        Some("alimentacao"),
        "manual",
    );
    spend.transaction_date = NaiveDate::from_ymd_opt(2026, 1, 15).unwrap();
    store.upsert_transactions(&[spend]).await.unwrap();

    let status = store.budget_status_for_month("2026-01").await.unwrap();
    assert_eq!(status.len(), 2);
    assert_eq!(status[0].category_id, "alimentacao");
    assert_eq!(status[0].budget_amount, Decimal::new(10000, 2));
    assert_eq!(status[0].actual_amount, Decimal::new(12000, 2));
    assert_eq!(status[0].usage_pct, Decimal::new(12000, 2));
    assert!(status[0].alert);
    assert_eq!(status[0].alert_threshold_pct, 80);
    assert_eq!(status[1].category_id, "transporte");
    assert_eq!(status[1].budget_amount, Decimal::new(5000, 2));
    assert_eq!(status[1].actual_amount, Decimal::ZERO);
    assert_eq!(status[1].usage_pct, Decimal::ZERO);
    assert!(!status[1].alert);
}

fn day(year: i32, month: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(year, month, day).expect("valid date")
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

#[tokio::test(flavor = "current_thread")]
#[serial]
async fn postgres_store_migrations_bookkeeping() {
    let (_cluster, store) = setup().await;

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
#[serial]
async fn postgres_store_forecasts_and_templates() {
    let (_cluster, store) = setup().await;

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

#[tokio::test(flavor = "current_thread")]
#[serial]
async fn postgres_store_plan_scenarios_and_changes() {
    let (_cluster, store) = setup().await;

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

#[tokio::test(flavor = "current_thread")]
#[serial]
async fn postgres_store_reports_and_views() {
    let (_cluster, store) = setup().await;

    let mut checking = account("acc-1");
    checking.account_type = "checking".to_string();
    let mut card = account("acc-card");
    card.account_type = "credit".to_string();
    store.upsert_accounts(&[checking, card]).await.unwrap();

    let mut t1 = transaction(
        "tx-mercado",
        "manual",
        "Compra Mercado",
        Some("Mercado"),
        Decimal::new(-10000, 2),
        Some("alimentacao"),
        "manual",
    );
    t1.merchant_name = Some("Mercado Exemplo".to_string());
    t1.purpose = Some("Casa".to_string());
    t1.context = Some("contexto".to_string());

    let mut t2 = transaction(
        "tx-uber",
        "pluggy",
        "Uber Viagem",
        None,
        Decimal::new(-5000, 2),
        None,
        "unclassified",
    );
    t2.transaction_date = day(2026, 2, 11);
    t2.merchant_name = None;
    t2.purpose = None;
    t2.context = None;

    let mut t3 = transaction(
        "tx-salario",
        "pluggy",
        "Salário",
        Some("Salário"),
        Decimal::new(20000, 2),
        Some("salario"),
        "rule",
    );
    t3.transaction_date = day(2026, 2, 12);
    t3.merchant_name = Some("Empresa X".to_string());
    t3.context = Some("contexto".to_string());

    let mut t4 = transaction(
        "tx-card",
        "pluggy",
        "Restaurante X",
        Some("Restaurante"),
        Decimal::new(-8000, 2),
        Some("alimentacao"),
        "rule",
    );
    t4.account_id = Some("acc-card".to_string());
    t4.transaction_date = day(2026, 2, 15);
    t4.merchant_name = Some("Restaurante Y".to_string());
    t4.payment_status = "pending".to_string();
    t4.context = Some("contexto".to_string());

    let mut t5 = transaction(
        "tx-padaria",
        "manual",
        "Padaria",
        Some("Padaria"),
        Decimal::new(-3000, 2),
        Some("alimentacao"),
        "manual",
    );
    t5.transaction_date = day(2026, 3, 5);
    t5.merchant_name = None;
    t5.purpose = None;
    t5.context = None;

    store
        .upsert_transactions(&[t1, t2, t3, t4, t5])
        .await
        .unwrap();

    let snapshot = AccountSnapshotRecord {
        snapshot_id: "snap-check".to_string(),
        account_id: "acc-1".to_string(),
        snapshot_date: day(2026, 2, 1),
        balance: Some(Decimal::new(100000, 2)),
        credit_limit: None,
        currency_code: Some("BRL".to_string()),
        source: "manual".to_string(),
        actor_id: "actor".to_string(),
        idempotency_key: "snap-check".to_string(),
        metadata_json: json!({}),
        created_at: ts(2, 1, 10),
    };
    store.insert_account_snapshots(&[snapshot]).await.unwrap();

    let mut forecast_report = forecast(
        "forecast-report",
        Some(day(2026, 2, 20)),
        Decimal::new(10000, 2),
        "ativo",
    );
    forecast_report.description = "Previsão mercado".to_string();
    forecast_report.category_id = Some("alimentacao".to_string());
    forecast_report.account_id = Some("acc-1".to_string());
    store.upsert_forecasts(&[forecast_report]).await.unwrap();

    let spend = store.monthly_spend(Some("2026-02")).await.unwrap();
    let mercado = spend
        .iter()
        .find(|row| row.category_id == "alimentacao" && row.account_id == "acc-1")
        .expect("alimentacao spend row");
    assert_eq!(mercado.expenses, Decimal::new(10000, 2));
    assert_eq!(mercado.expense_count, 1);
    let sem_categoria = spend
        .iter()
        .find(|row| row.category_id == "sem-categoria" && row.account_id == "acc-1")
        .expect("uncategorized spend row");
    assert_eq!(sem_categoria.expenses, Decimal::new(5000, 2));

    let flow = store.cashflow(12).await.unwrap();
    let feb = flow
        .iter()
        .find(|row| row.month_ref == "2026-02")
        .expect("february cashflow");
    assert_eq!(feb.income, Decimal::new(20000, 2));
    assert_eq!(feb.expenses, Decimal::new(15000, 2));
    assert_eq!(feb.expense_reduction, Decimal::ZERO);
    assert_eq!(feb.net, Decimal::new(5000, 2));
    let mar = flow
        .iter()
        .find(|row| row.month_ref == "2026-03")
        .expect("march cashflow");
    assert_eq!(mar.expenses, Decimal::new(3000, 2));
    let latest_flow = store.cashflow(1).await.unwrap();
    assert_eq!(latest_flow.len(), 1);
    assert_eq!(latest_flow[0].month_ref, "2026-03");

    let month_flow = store.cashflow_month("2026-02").await.unwrap();
    assert_eq!(month_flow.income, Decimal::new(20000, 2));
    assert_eq!(month_flow.expenses, Decimal::new(15000, 2));
    assert_eq!(month_flow.net, Decimal::new(5000, 2));
    assert_eq!(month_flow.opening_balance, None);
    assert_eq!(month_flow.closing_balance, Some(Decimal::new(105000, 2)));

    let reportable_flow = store.cashflow_reportable().await.unwrap();
    assert!(!reportable_flow.is_empty());
    assert!(reportable_flow.iter().any(|row| row.month_ref == "2026-02"));

    let balance = store
        .checking_balance_at(day(2026, 2, 28))
        .await
        .unwrap()
        .expect("checking balance");
    assert_eq!(balance.balance, Decimal::new(105000, 2));
    assert_eq!(balance.accounts_considered, 1);
    assert_eq!(balance.snapshot_anchor_date, Some(day(2026, 2, 1)));
    assert!(store
        .checking_balance_at(day(2026, 1, 1))
        .await
        .unwrap()
        .is_none());

    let fva = store.forecast_vs_actual(Some("2026-02")).await.unwrap();
    let fva_row = fva
        .iter()
        .find(|row| row.forecast_id == "forecast-report")
        .expect("forecast vs actual row");
    assert_eq!(fva_row.month_ref, "2026-02");
    assert_eq!(fva_row.forecast_amount, Decimal::new(10000, 2));
    assert_eq!(fva_row.actual_amount, Decimal::new(10000, 2));
    assert_eq!(fva_row.variance, Decimal::ZERO);

    let cards = store.card_summary(Some("2026-02")).await.unwrap();
    let card_row = cards
        .iter()
        .find(|row| row.account_id == "acc-card")
        .expect("card summary row");
    assert_eq!(card_row.month_ref, "2026-02");
    assert_eq!(card_row.total_charges, Decimal::new(8000, 2));
    assert_eq!(card_row.open_amount, Decimal::new(8000, 2));
    assert_eq!(card_row.installments_future, Decimal::ZERO);
    assert_eq!(card_row.transaction_count, 1);
    let open_cards = store.cards_open_now().await.unwrap();
    assert!(open_cards.iter().all(|row| row.account_id == "acc-card"));

    let closed = store
        .card_closed_transactions(Some("2026-02"))
        .await
        .unwrap();
    let closed_row = closed
        .iter()
        .find(|row| row.transaction_id == "tx-card")
        .expect("card closed row");
    assert_eq!(closed_row.account_id, "acc-card");
    assert_eq!(closed_row.amount, Decimal::new(-8000, 2));
    assert_eq!(closed_row.label, "Restaurante X");
    assert_eq!(closed_row.description, "Restaurante");
    assert_eq!(closed_row.metadata_json, json!({"origin": "test"}));

    let card_reportable = store
        .card_reportable_transactions(Some("2026-02"))
        .await
        .unwrap();
    let card_reportable_row = card_reportable
        .iter()
        .find(|row| row.transaction_id == "tx-card")
        .expect("card reportable row");
    assert_eq!(card_reportable_row.amount, Decimal::new(8000, 2));

    let uncategorized = store.uncategorized(10).await.unwrap();
    assert_eq!(
        uncategorized
            .iter()
            .map(|row| row.transaction_id.as_str())
            .collect::<Vec<_>>(),
        vec!["tx-uber"]
    );
    assert_eq!(uncategorized[0].amount, Decimal::new(-5000, 2));
    assert_eq!(store.count_uncategorized().await.unwrap(), 1);

    let context_rows = store.transactions_with_context(10).await.unwrap();
    assert_eq!(
        context_rows
            .iter()
            .map(|row| row.transaction_id.as_str())
            .collect::<Vec<_>>(),
        vec!["tx-card", "tx-salario", "tx-mercado"]
    );
    assert_eq!(store.count_transactions_with_context().await.unwrap(), 3);

    let latest_uncategorized = store.latest_uncategorized_transactions(10).await.unwrap();
    assert_eq!(
        latest_uncategorized
            .iter()
            .map(|row| row.transaction_id.as_str())
            .collect::<Vec<_>>(),
        vec!["tx-padaria", "tx-uber"]
    );

    let pulse = store.daily_pulse(day(2026, 2, 1)).await.unwrap();
    assert_eq!(pulse.len(), 5);
    let pulse_row = pulse
        .iter()
        .find(|row| row.transaction_id == "tx-mercado")
        .expect("daily pulse row");
    assert_eq!(pulse_row.amount, Decimal::new(-10000, 2));

    let found = store
        .find_transactions_by_description("mercado", 10)
        .await
        .unwrap();
    assert_eq!(
        found
            .iter()
            .map(|row| row.transaction_id.as_str())
            .collect::<Vec<_>>(),
        vec!["tx-mercado"]
    );

    let effective = store
        .effective_transactions_window(Some("acc-1"), day(2026, 2, 1), day(2026, 2, 28))
        .await
        .unwrap();
    assert_eq!(
        effective
            .iter()
            .map(|row| row.transaction_id.as_str())
            .collect::<Vec<_>>(),
        vec!["tx-salario", "tx-uber", "tx-mercado"]
    );
    let raw_window = store
        .transactions_in_date_range(Some("acc-1"), day(2026, 2, 1), day(2026, 2, 28))
        .await
        .unwrap();
    assert_eq!(
        raw_window
            .iter()
            .map(|row| row.transaction_id.as_str())
            .collect::<Vec<_>>(),
        vec!["tx-mercado", "tx-uber", "tx-salario"]
    );
    assert_eq!(
        store.latest_pluggy_transaction_date().await.unwrap(),
        Some(day(2026, 2, 15))
    );

    assert_eq!(
        store
            .pending_human_descriptions(10)
            .await
            .unwrap()
            .iter()
            .map(|row| row.transaction_id.as_str())
            .collect::<Vec<_>>(),
        vec!["tx-uber"]
    );
    assert_eq!(
        store
            .pending_merchants(10)
            .await
            .unwrap()
            .iter()
            .map(|row| row.transaction_id.as_str())
            .collect::<Vec<_>>(),
        vec!["tx-padaria"]
    );
    assert_eq!(
        store
            .pending_purposes(Decimal::new(1000, 2), 10)
            .await
            .unwrap()
            .iter()
            .map(|row| row.transaction_id.as_str())
            .collect::<Vec<_>>(),
        vec!["tx-padaria"]
    );
    assert_eq!(store.count_pending_human_descriptions().await.unwrap(), 1);
    assert_eq!(store.count_pending_merchants().await.unwrap(), 1);
    assert_eq!(
        store
            .count_pending_purposes(Decimal::new(1000, 2))
            .await
            .unwrap(),
        1
    );

    let same_day = store
        .transactions_on_date(day(2026, 2, 10), "acc-1", "none")
        .await
        .unwrap();
    assert_eq!(same_day.len(), 1);
    assert_eq!(same_day[0].description, "Compra Mercado");
    assert_eq!(same_day[0].amount, Decimal::new(-10000, 2));
    assert_eq!(same_day[0].order, None);
    assert!(store
        .transactions_on_date(day(2026, 2, 10), "acc-1", "tx-mercado")
        .await
        .unwrap()
        .is_empty());

    let similar = store
        .similar_transactions("mercado", "other", false)
        .await
        .unwrap();
    assert_eq!(
        similar
            .iter()
            .map(|row| row.transaction_id.as_str())
            .collect::<Vec<_>>(),
        vec!["tx-mercado"]
    );
    let similar_uncategorized = store
        .similar_transactions("uber", "other", true)
        .await
        .unwrap();
    assert_eq!(
        similar_uncategorized
            .iter()
            .map(|row| row.transaction_id.as_str())
            .collect::<Vec<_>>(),
        vec!["tx-uber"]
    );

    let donors = store
        .find_anatomy_donors("Mercado Exemplo", "other")
        .await
        .unwrap();
    assert_eq!(
        donors
            .iter()
            .map(|row| row.transaction_id.as_str())
            .collect::<Vec<_>>(),
        vec!["tx-mercado"]
    );
    assert!(store
        .find_anatomy_donors("Mercado Exemplo", "tx-mercado")
        .await
        .unwrap()
        .is_empty());

    let candidates = store.replicable_anatomy_candidates(20).await.unwrap();
    assert_eq!(
        candidates
            .iter()
            .map(|row| row.transaction_id.as_str())
            .collect::<Vec<_>>(),
        vec!["tx-padaria", "tx-uber"]
    );
}

#[tokio::test(flavor = "current_thread")]
#[serial]
async fn postgres_store_transaction_mutations() {
    let (_cluster, store) = setup().await;

    store.upsert_accounts(&[account("acc-1")]).await.unwrap();
    let tx = transaction(
        "tx-mut",
        "manual",
        "Lançamento",
        Some("Original"),
        Decimal::new(-1000, 2),
        Some("alimentacao"),
        "manual",
    );
    store.upsert_transactions(&[tx]).await.unwrap();

    store
        .annotate_transaction(
            "tx-mut",
            Some("cat-1"),
            Some("manual"),
            Some("trace-1"),
            "actor-2",
            "annotate-key",
        )
        .await
        .unwrap();
    let annotated = store.transaction_by_id("tx-mut").await.unwrap().unwrap();
    assert_eq!(annotated.category_id.as_deref(), Some("cat-1"));
    assert_eq!(annotated.category_source, "manual");
    assert_eq!(annotated.classifier_trace.as_deref(), Some("trace-1"));
    assert_eq!(annotated.actor_id, "actor-2");
    assert_eq!(annotated.idempotency_key, "annotate-key");
    assert!(store
        .annotate_transaction("missing", None, None, None, "actor", "key")
        .await
        .is_err());

    store
        .update_transaction_anatomy(
            "tx-mut",
            TransactionAnatomyPatch {
                description: Some("Nova descrição"),
                merchant_name: Some("Mercado"),
                purpose: Some("Casa"),
                classifier_trace: Some("trace-2"),
                context: Some("contexto"),
            },
            "actor-3",
            "anatomy-key",
        )
        .await
        .unwrap();
    let anatomy = store.transaction_by_id("tx-mut").await.unwrap().unwrap();
    assert_eq!(anatomy.description.as_deref(), Some("Nova descrição"));
    assert_eq!(anatomy.merchant_name.as_deref(), Some("Mercado"));
    assert_eq!(anatomy.purpose.as_deref(), Some("Casa"));
    assert_eq!(anatomy.classifier_trace.as_deref(), Some("trace-2"));
    assert_eq!(anatomy.context.as_deref(), Some("contexto"));

    store
        .set_commitment_tier("tx-mut", Some("locked"), "actor", "tier-1")
        .await
        .unwrap();
    assert_eq!(
        store.commitment_tier_overrides().await.unwrap(),
        vec![("tx-mut".to_string(), "locked".to_string())]
    );
    store
        .set_commitment_tier("tx-mut", Some("variable"), "actor", "tier-2")
        .await
        .unwrap();
    assert_eq!(
        store.commitment_tier_overrides().await.unwrap(),
        vec![("tx-mut".to_string(), "variable".to_string())]
    );
    store
        .set_commitment_tier("tx-mut", None, "actor", "tier-3")
        .await
        .unwrap();
    assert!(store.commitment_tier_overrides().await.unwrap().is_empty());

    let event = AuditEvent {
        event_id: "evt-1".to_string(),
        entity_type: "transaction".to_string(),
        entity_id: "tx-mut".to_string(),
        action: "annotate".to_string(),
        actor_id: "actor".to_string(),
        event_timestamp: ts(2, 10, 12),
        idempotency_key: "evt-key-1".to_string(),
        diff_json: json!({"field": "category"}),
    };
    assert_eq!(
        store
            .insert_audit_events(std::slice::from_ref(&event))
            .await
            .unwrap(),
        1
    );
    let mut duplicate = event.clone();
    duplicate.action = "changed".to_string();
    assert_eq!(store.insert_audit_events(&[duplicate]).await.unwrap(), 1);
    assert_eq!(store.count_rows("audit_log").await.unwrap(), 1);

    store
        .mark_enrichment_attempted("tx-mut", "actor", "enrich-key")
        .await
        .unwrap();
    let marked = store.transaction_by_id("tx-mut").await.unwrap().unwrap();
    assert!(marked.enrichment_attempted_at.is_some());
    assert_eq!(store.count_rows("audit_log").await.unwrap(), 2);
    assert!(store
        .mark_enrichment_attempted("missing", "actor", "enrich-key-2")
        .await
        .is_err());

    let detail = store
        .transaction_split_detail("tx-mut")
        .await
        .unwrap()
        .unwrap();
    assert!(detail.split.is_none());
    assert!(detail.lines.is_empty());
    assert!(detail.items.is_empty());
    assert!(store
        .transaction_split_detail("missing")
        .await
        .unwrap()
        .is_none());
    assert!(store
        .split_candidates(day(2026, 1, 1))
        .await
        .unwrap()
        .is_empty());
    assert!(store.item_prices("cafe", None).await.unwrap().is_empty());

    store.delete_transaction("tx-mut").await.unwrap();
    assert!(store.transaction_by_id("tx-mut").await.unwrap().is_none());
    assert!(store.delete_transaction("tx-mut").await.is_err());
}

#[tokio::test(flavor = "current_thread")]
#[serial]
async fn postgres_splits_apply_detail_route_and_clear() {
    let (_cluster, store) = setup().await;

    store.upsert_accounts(&[account("acc-1")]).await.unwrap();
    let tx = transaction(
        "tx-split",
        "manual",
        "Mercado",
        Some("Compra"),
        Decimal::new(-10000, 2),
        Some("alimentacao"),
        "manual",
    );
    store.upsert_transactions(&[tx]).await.unwrap();

    let parent_amount = Decimal::new(-10000, 2);
    let payload: SplitPayload = serde_json::from_value(json!({
        "source": "receipt",
        "notes": "compra dividida",
        "metadata": {"channel": "test"},
        "lines": [
            {
                "description": "Mercado",
                "amount": "-60.00",
                "categoryId": "alimentacao:mercado",
                "context": "ctx-a",
                "metadata": {"line": 1}
            },
            {
                "description": "Limpeza",
                "amount": "-40.00",
                "categoryId": "casa:limpeza",
                "metadata": {"line": 2}
            }
        ],
        "items": [
            {
                "description": "Arroz",
                "quantity": "2",
                "unit": "kg",
                "unitPrice": "15.00",
                "totalPrice": "30.00",
                "code": "SKU-1",
                "storeName": "Loja Teste",
                "splitLineIndex": 0,
                "metadata": {"aisle": 1}
            },
            {
                "description": "Sabao",
                "quantity": "1",
                "unit": "un",
                "unitPrice": "10.00",
                "totalPrice": "10.00"
            }
        ]
    }))
    .unwrap();
    let preview = validate_split_payload("tx-split", parent_amount, payload).unwrap();
    let (split, lines, items) = build_split_records(
        "tx-split",
        "actor-split",
        Some("receipt"),
        Some("compra dividida"),
        Some(json!({"channel": "test"})),
        &preview,
        ts(2, 12, 10),
    )
    .unwrap();

    assert!(store
        .apply_transaction_split(&split, &[], &[])
        .await
        .unwrap_err()
        .to_string()
        .contains("pelo menos uma linha"));
    store
        .apply_transaction_split(&split, &lines, &items)
        .await
        .unwrap();

    let detail = store
        .transaction_split_detail("tx-split")
        .await
        .unwrap()
        .expect("split detail");
    assert_eq!(detail.parent.transaction_id, "tx-split");
    let stored_split = detail.split.expect("active split");
    assert_eq!(stored_split.split_id, split.split_id);
    assert_eq!(stored_split.status, "active");
    assert_eq!(stored_split.source, "receipt");
    assert_eq!(stored_split.notes.as_deref(), Some("compra dividida"));
    assert_eq!(stored_split.metadata_json, json!({"channel": "test"}));
    assert_eq!(stored_split.actor_id, "actor-split");
    assert_eq!(stored_split.idempotency_key, split.idempotency_key);
    assert_eq!(detail.lines.len(), 2);
    assert_eq!(detail.lines[0].line_index, 0);
    assert_eq!(detail.lines[0].description, "Mercado");
    assert_eq!(detail.lines[0].amount, Decimal::new(-6000, 2));
    assert_eq!(
        detail.lines[0].category_id.as_deref(),
        Some("alimentacao:mercado")
    );
    assert_eq!(detail.lines[0].context.as_deref(), Some("ctx-a"));
    assert_eq!(detail.lines[0].metadata_json, json!({"line": 1}));
    assert_eq!(detail.lines[1].line_index, 1);
    assert_eq!(detail.lines[1].amount, Decimal::new(-4000, 2));
    assert_eq!(detail.items.len(), 2);
    assert_eq!(detail.items[0].receipt_item_id, items[0].receipt_item_id);
    assert_eq!(
        detail.items[0].split_line_id.as_deref(),
        Some(detail.lines[0].split_line_id.as_str())
    );
    assert_eq!(detail.items[0].quantity, Some(Decimal::new(200, 2)));
    assert_eq!(detail.items[0].unit.as_deref(), Some("kg"));
    assert_eq!(detail.items[0].unit_price, Some(Decimal::new(1500, 2)));
    assert_eq!(detail.items[0].total_price, Some(Decimal::new(3000, 2)));
    assert_eq!(detail.items[0].code.as_deref(), Some("SKU-1"));
    assert_eq!(detail.items[0].store_name.as_deref(), Some("Loja Teste"));
    assert_eq!(detail.items[0].metadata_json, json!({"aisle": 1}));
    assert_eq!(detail.items[1].split_line_id, None);

    let first_line_id = detail.lines[0].split_line_id.clone();
    store
        .annotate_transaction(
            &first_line_id,
            Some("casa:limpeza"),
            Some("manual"),
            Some("trace-line"),
            "actor-line",
            "split-annotate",
        )
        .await
        .unwrap();
    let detail = store
        .transaction_split_detail("tx-split")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(detail.lines[0].category_id.as_deref(), Some("casa:limpeza"));
    assert_eq!(detail.lines[0].category_source, "manual");
    assert_eq!(detail.lines[0].context.as_deref(), Some("trace-line"));
    assert_eq!(detail.lines[0].actor_id, "actor-line");
    assert_eq!(detail.lines[0].idempotency_key, "split-annotate");

    let second_line_id = detail.lines[1].split_line_id.clone();
    store
        .update_transaction_anatomy(
            &second_line_id,
            TransactionAnatomyPatch {
                description: Some("Limpeza atualizada"),
                merchant_name: Some("Mercado Pai"),
                purpose: Some("Casa Pai"),
                classifier_trace: Some("trace-anatomy"),
                context: None,
            },
            "actor-anatomy",
            "split-anatomy",
        )
        .await
        .unwrap();
    let detail = store
        .transaction_split_detail("tx-split")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(detail.lines[1].description, "Limpeza atualizada");
    assert_eq!(detail.lines[1].context.as_deref(), Some("trace-anatomy"));
    assert_eq!(detail.parent.merchant_name.as_deref(), Some("Mercado Pai"));
    assert_eq!(detail.parent.purpose.as_deref(), Some("Casa Pai"));

    let replacement_payload: SplitPayload = serde_json::from_value(json!({
        "source": "manual",
        "lines": [
            {
                "description": "Tudo",
                "amount": "-100.00",
                "categoryId": "casa"
            }
        ]
    }))
    .unwrap();
    let preview = validate_split_payload("tx-split", parent_amount, replacement_payload).unwrap();
    let (replacement_split, replacement_lines, replacement_items) = build_split_records(
        "tx-split",
        "actor-replace",
        Some("manual"),
        None,
        None,
        &preview,
        ts(2, 13, 10),
    )
    .unwrap();
    assert!(replacement_items.is_empty());
    store
        .apply_transaction_split(&replacement_split, &replacement_lines, &replacement_items)
        .await
        .unwrap();
    let detail = store
        .transaction_split_detail("tx-split")
        .await
        .unwrap()
        .unwrap();
    assert_ne!(replacement_split.split_id, split.split_id);
    assert_eq!(
        detail.split.as_ref().map(|row| row.split_id.as_str()),
        Some(replacement_split.split_id.as_str())
    );
    assert_eq!(detail.lines.len(), 1);
    assert_eq!(detail.lines[0].description, "Tudo");
    assert_eq!(detail.lines[0].amount, Decimal::new(-10000, 2));
    assert!(detail.items.is_empty());

    store
        .clear_transaction_split("tx-split", "actor-clear", "split-clear", Some("motivo"))
        .await
        .unwrap();
    let detail = store
        .transaction_split_detail("tx-split")
        .await
        .unwrap()
        .unwrap();
    assert!(detail.split.is_none());
    assert!(detail.lines.is_empty());
    assert!(detail.items.is_empty());
    store
        .clear_transaction_split("tx-missing", "actor-clear", "split-clear-2", None)
        .await
        .unwrap();
}

#[tokio::test(flavor = "current_thread")]
#[serial]
async fn postgres_splits_candidates_and_item_prices() {
    let (_cluster, store) = setup().await;

    store.upsert_accounts(&[account("acc-1")]).await.unwrap();
    let mut tx_a = transaction(
        "tx-a",
        "manual",
        "Mercado Alpha",
        Some("Mercado"),
        Decimal::new(-8000, 2),
        Some("alimentacao:mercado"),
        "manual",
    );
    tx_a.classifier_trace = Some("ctx-a".to_string());
    let mut tx_b = transaction(
        "tx-b",
        "manual",
        "Cafe Antigo",
        Some("Cafe Antigo"),
        Decimal::new(-2000, 2),
        Some("alimentacao:cafe"),
        "manual",
    );
    tx_b.transaction_date = day(2026, 1, 15);
    let mut tx_c = transaction(
        "tx-c",
        "manual",
        "Padaria",
        Some("Padaria"),
        Decimal::new(-500, 2),
        Some("alimentacao:padaria"),
        "manual",
    );
    tx_c.transaction_date = day(2026, 2, 12);
    tx_c.classifier_trace = None;
    store
        .upsert_transactions(&[tx_a, tx_b, tx_c])
        .await
        .unwrap();

    store
        .apply_sql(
            "
            INSERT INTO split_review_policies (
              policy_id, name, match_type, match_value, min_abs_amount, status,
              actor_id, idempotency_key, metadata_json, created_at, updated_at
            ) VALUES
              ('policy-account', 'Conta', 'account_id', 'acc-1', 50.00, 'active',
               'actor', 'policy-account', '{}'::jsonb,
               TIMESTAMPTZ '2026-01-01 00:00:00+00', TIMESTAMPTZ '2026-01-01 00:00:00+00'),
              ('policy-category', 'Alimentacao', 'category_prefix', 'alimentacao', 10.00, 'active',
               'actor', 'policy-category', '{}'::jsonb,
               TIMESTAMPTZ '2026-01-01 00:00:00+00', TIMESTAMPTZ '2026-01-01 00:00:00+00'),
              ('policy-desc', 'Mercado', 'description_contains', 'mercado', NULL, 'active',
               'actor', 'policy-desc', '{}'::jsonb,
               TIMESTAMPTZ '2026-01-01 00:00:00+00', TIMESTAMPTZ '2026-01-01 00:00:00+00'),
              ('policy-padaria', 'Padaria', 'description_contains', 'padaria', NULL, 'active',
               'actor', 'policy-padaria', '{}'::jsonb,
               TIMESTAMPTZ '2026-01-01 00:00:00+00', TIMESTAMPTZ '2026-01-01 00:00:00+00'),
              ('policy-inactive', 'Inativa', 'description_contains', 'mercado', NULL, 'inactive',
               'actor', 'policy-inactive', '{}'::jsonb,
               TIMESTAMPTZ '2026-01-01 00:00:00+00', TIMESTAMPTZ '2026-01-01 00:00:00+00')
            ",
        )
        .await
        .unwrap();

    let candidates = store.split_candidates(day(2026, 2, 1)).await.unwrap();
    assert_eq!(
        candidates
            .iter()
            .map(|row| row.transaction_id.as_str())
            .collect::<Vec<_>>(),
        vec!["tx-c", "tx-a", "tx-a", "tx-a"]
    );
    assert_eq!(
        candidates
            .iter()
            .map(|row| row.policy_id.as_str())
            .collect::<Vec<_>>(),
        vec![
            "policy-padaria",
            "policy-account",
            "policy-category",
            "policy-desc"
        ]
    );
    assert!(candidates.iter().all(|row| row.transaction_id != "tx-b"));
    let tx_a_row = &candidates[1];
    assert_eq!(tx_a_row.transaction_date, day(2026, 2, 10));
    assert_eq!(tx_a_row.description, "Mercado");
    assert_eq!(tx_a_row.amount, Decimal::new(-8000, 2));
    assert_eq!(tx_a_row.account_id.as_deref(), Some("acc-1"));
    assert_eq!(tx_a_row.category_id.as_deref(), Some("alimentacao:mercado"));
    assert_eq!(tx_a_row.context.as_deref(), Some("ctx-a"));
    assert_eq!(tx_a_row.policy_name, "Conta");
    assert_eq!(tx_a_row.match_type, "account_id");

    let payload: SplitPayload = serde_json::from_value(json!({
        "lines": [
            {
                "description": "Mercado",
                "amount": "-80.00",
                "categoryId": "alimentacao:mercado"
            }
        ],
        "items": [
            {
                "description": "Cafe Especial",
                "quantity": "2",
                "unit": "un",
                "unitPrice": "5.50",
                "totalPrice": "11.00",
                "code": "CAFE-1",
                "storeName": "Loja Cafe",
                "splitLineIndex": 0
            },
            {
                "description": "Pao",
                "quantity": "1",
                "unitPrice": "3.00",
                "totalPrice": "3.00"
            }
        ]
    }))
    .unwrap();
    let preview = validate_split_payload("tx-a", Decimal::new(-8000, 2), payload).unwrap();
    let (split, lines, items) = build_split_records(
        "tx-a",
        "actor-split",
        None,
        None,
        None,
        &preview,
        ts(2, 12, 10),
    )
    .unwrap();
    store
        .apply_transaction_split(&split, &lines, &items)
        .await
        .unwrap();

    let candidates = store.split_candidates(day(2026, 2, 1)).await.unwrap();
    assert!(candidates.iter().all(|row| row.transaction_id != "tx-a"));
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].transaction_id, "tx-c");

    let prices = store.item_prices("", None).await.unwrap();
    assert_eq!(prices.len(), 2);
    assert_eq!(prices[0].transaction_id, "tx-a");
    assert_eq!(prices[0].transaction_date, day(2026, 2, 10));
    assert_eq!(prices[0].description, "Cafe Especial");
    assert_eq!(prices[0].quantity, Some(Decimal::new(200, 2)));
    assert_eq!(prices[0].unit.as_deref(), Some("un"));
    assert_eq!(prices[0].unit_price, Some(Decimal::new(550, 2)));
    assert_eq!(prices[0].total_price, Some(Decimal::new(1100, 2)));
    assert_eq!(prices[0].code.as_deref(), Some("CAFE-1"));
    assert_eq!(prices[0].store_name.as_deref(), Some("Loja Cafe"));
    assert_eq!(prices[0].parent_description, "Mercado");
    assert_eq!(prices[1].description, "Pao");
    assert_eq!(prices[1].code, None);

    let cafe = store.item_prices("CAFE", None).await.unwrap();
    assert_eq!(cafe.len(), 1);
    assert_eq!(cafe[0].description, "Cafe Especial");
    assert!(store
        .item_prices("pao", Some(day(2026, 2, 11)))
        .await
        .unwrap()
        .is_empty());
    assert_eq!(
        store
            .item_prices("pao", Some(day(2026, 2, 10)))
            .await
            .unwrap()
            .len(),
        1
    );

    store
        .clear_transaction_split("tx-a", "actor-clear", "clear-key", None)
        .await
        .unwrap();
    assert!(store.item_prices("", None).await.unwrap().is_empty());
    let candidates = store.split_candidates(day(2026, 2, 1)).await.unwrap();
    assert!(candidates.iter().any(|row| row.transaction_id == "tx-a"));
}

#[tokio::test(flavor = "current_thread")]
#[serial]
async fn postgres_store_cnpj_cache_found_and_not_found() {
    let (_cluster, store) = setup().await;

    let found = CnpjInfo {
        cnpj: "12345678000190".to_string(),
        razao_social: "Empresa Exemplo Ltda".to_string(),
        nome_fantasia: Some("Exemplo".to_string()),
        cnae_fiscal: 5611201,
        cnae_descricao: "Restaurantes".to_string(),
        cnaes_secundarios: vec![(5611202, "Serviços de alimentação".to_string())],
    };
    store
        .write_cnpj_cache("12345678000190", Some(&found))
        .await
        .unwrap();
    store
        .write_cnpj_cache("00000000000191", None)
        .await
        .unwrap();

    let hit = store
        .read_cnpj_cache("12345678000190")
        .await
        .unwrap()
        .expect("found entry present")
        .expect("found entry has data");
    assert_eq!(hit.cnpj, "12345678000190");
    assert_eq!(hit.razao_social, "Empresa Exemplo Ltda");
    assert_eq!(hit.nome_fantasia.as_deref(), Some("Exemplo"));
    assert_eq!(hit.cnae_fiscal, 5611201);
    assert_eq!(hit.cnae_descricao, "Restaurantes");
    assert_eq!(
        hit.cnaes_secundarios,
        vec![(5611202, "Serviços de alimentação".to_string())]
    );

    let cached_404 = store.read_cnpj_cache("00000000000191").await.unwrap();
    assert!(
        matches!(cached_404, Some(None)),
        "cached 404 must read back as Some(None)"
    );
    assert!(store
        .read_cnpj_cache("99999999000191")
        .await
        .unwrap()
        .is_none());
}

#[tokio::test(flavor = "current_thread")]
#[serial]
async fn postgres_store_semantics_exact_money_and_newest_first() {
    let (_cluster, store) = setup().await;
    store.upsert_accounts(&[account("acc-1")]).await.unwrap();

    // Money is the exact NUMERIC(18, 2): cents add up without float drift and
    // report totals keep their two decimal places.
    let dime = transaction(
        "tx-dime",
        "manual",
        "Padaria",
        None,
        Decimal::new(-10, 2),
        Some("alimentacao"),
        "manual",
    );
    let twenty = transaction(
        "tx-twenty",
        "manual",
        "Padaria",
        None,
        Decimal::new(-20, 2),
        Some("alimentacao"),
        "manual",
    );
    let even = transaction(
        "tx-even",
        "manual",
        "Feira",
        None,
        Decimal::new(-15000, 2),
        Some("feira"),
        "manual",
    );
    store
        .upsert_transactions(&[dime, twenty, even])
        .await
        .unwrap();
    let spend = store.monthly_spend(Some("2026-02")).await.unwrap();
    let padaria = spend
        .iter()
        .find(|row| row.category_id == "alimentacao")
        .expect("alimentacao spend row");
    assert_eq!(padaria.expenses.to_string(), "0.30");
    let feira = spend
        .iter()
        .find(|row| row.category_id == "feira")
        .expect("feira spend row");
    assert_eq!(feira.expenses.to_string(), "150.00");

    // Listings by creation are newest first by the full timestamp, then by id.
    let base = PlanScenarioRecord {
        scenario_id: "scenario-a".to_string(),
        name: "Cenário A".to_string(),
        description: None,
        status: "ativo".to_string(),
        promoted_at: None,
        metadata_json: json!({}),
        actor_id: "actor".to_string(),
        idempotency_key: "scenario-a-key".to_string(),
        created_at: ts(3, 1, 9),
        updated_at: ts(3, 1, 9),
    };
    let mut later_same_second = base.clone();
    later_same_second.scenario_id = "scenario-b".to_string();
    later_same_second.idempotency_key = "scenario-b-key".to_string();
    later_same_second.created_at = ts(3, 1, 9) + chrono::Duration::milliseconds(250);
    later_same_second.updated_at = later_same_second.created_at;
    let mut tied = base.clone();
    tied.scenario_id = "scenario-c".to_string();
    tied.idempotency_key = "scenario-c-key".to_string();
    store
        .upsert_plan_scenarios(&[base, later_same_second, tied])
        .await
        .unwrap();
    let listed = store.list_plan_scenarios(None).await.unwrap();
    assert_eq!(
        listed
            .iter()
            .map(|row| row.scenario_id.as_str())
            .collect::<Vec<_>>(),
        vec!["scenario-b", "scenario-c", "scenario-a"]
    );
}
