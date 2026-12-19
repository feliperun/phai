use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use phai_core::models::{
    AccountRecord, AccountSnapshotRecord, CategoryBudgetRecord, CategoryRecord, RuleRecord,
    TransactionRecord,
};
use phai_core::storage::postgres::PostgresStore;
use phai_core::storage::{validate_table_name, FinanceStore};
use phai_core::test_support::postgres::PostgresCluster;
use rust_decimal::Decimal;
use serde_json::json;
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
