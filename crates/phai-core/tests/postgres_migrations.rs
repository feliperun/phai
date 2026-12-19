use phai_core::storage::postgres::PostgresStore;
use phai_core::storage::FinanceStore;
use phai_core::test_support::postgres::PostgresCluster;
use std::fs;
use std::path::{Path, PathBuf};

type ColumnSpec = (&'static str, &'static str, &'static str);
type TableSpec = (&'static str, &'static str, &'static [ColumnSpec]);
type ForeignKeySpec = (&'static str, &'static str, &'static str);
type ForeignKeyTableSpec = (&'static str, &'static [ForeignKeySpec]);

fn schema_dir(backend: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("schema")
        .join(backend)
}

fn migration_paths(backend: &str) -> Vec<PathBuf> {
    let dir = schema_dir(backend);
    let mut paths: Vec<PathBuf> = fs::read_dir(&dir)
        .unwrap_or_else(|err| panic!("read schema dir {}: {err}", dir.display()))
        .map(|entry| entry.expect("schema entry").path())
        .filter(|path| {
            path.extension().is_some_and(|ext| ext == "sql")
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| {
                        name.len() >= 4
                            && name.as_bytes()[..3].iter().all(u8::is_ascii_digit)
                            && name.as_bytes()[3] == b'_'
                    })
        })
        .collect();
    paths.sort();
    paths
}

fn migration_prefix(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.split_once('_'))
        .map(|(prefix, _)| prefix.to_string())
        .unwrap_or_else(|| panic!("migration file without numeric prefix: {}", path.display()))
}

async fn apply_tree_once(store: &PostgresStore, paths: &[PathBuf], pass: u32) {
    for path in paths {
        let sql =
            fs::read_to_string(path).unwrap_or_else(|err| panic!("read {}: {err}", path.display()));
        store
            .apply_sql(&sql)
            .await
            .unwrap_or_else(|err| panic!("apply pass {pass} {}: {err}", path.display()));
    }
}

#[test]
fn postgres_migrations_prefixes_match_sqlite() {
    let sqlite_prefixes: Vec<String> = migration_paths("sqlite")
        .iter()
        .map(|path| migration_prefix(path))
        .collect();
    let postgres_prefixes: Vec<String> = migration_paths("postgres")
        .iter()
        .map(|path| migration_prefix(path))
        .collect();

    assert!(
        !postgres_prefixes.is_empty(),
        "no Postgres migrations found"
    );
    assert!(
        postgres_prefixes.len() >= sqlite_prefixes.len(),
        "Postgres must cover every SQLite migration prefix"
    );
    assert_eq!(
        &postgres_prefixes[..sqlite_prefixes.len()],
        sqlite_prefixes.as_slice(),
        "Postgres and SQLite migration prefixes must correspond through 043"
    );
    assert_eq!(postgres_prefixes.first().map(String::as_str), Some("001"));
    assert_eq!(postgres_prefixes.last().map(String::as_str), Some("045"));
    for expected in ["041", "042", "043", "044", "045"] {
        assert!(
            postgres_prefixes.iter().any(|prefix| prefix == expected),
            "missing Postgres migration prefix {expected}"
        );
    }
    let postgres_only: Vec<&str> = postgres_prefixes[sqlite_prefixes.len()..]
        .iter()
        .map(String::as_str)
        .collect();
    assert_eq!(
        postgres_only,
        ["044", "045"],
        "Postgres-only split and receipt migrations follow 043"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn postgres_migrations_full_tree_applies_twice() {
    let cluster = PostgresCluster::start().expect("start throwaway Postgres cluster");
    let store = PostgresStore::new(cluster.url()).expect("create PostgresStore");
    let paths = migration_paths("postgres");
    assert_eq!(paths.len(), 45, "expected migrations 001 through 045");

    apply_tree_once(&store, &paths, 1).await;
    apply_tree_once(&store, &paths, 2).await;

    drop(store);
    drop(cluster);
}

#[tokio::test(flavor = "current_thread")]
async fn postgres_migrations_every_view_answers_select() {
    let cluster = PostgresCluster::start().expect("start throwaway Postgres cluster");
    let store = PostgresStore::new(cluster.url()).expect("create PostgresStore");
    let paths = migration_paths("postgres");
    apply_tree_once(&store, &paths, 1).await;
    apply_tree_once(&store, &paths, 2).await;

    let (client, connection) = tokio_postgres::connect(cluster.url(), tokio_postgres::NoTls)
        .await
        .expect("connect to throwaway Postgres cluster");
    let connection_task = tokio::spawn(async move {
        let _ = connection.await;
    });

    let rows = client
        .query(
            "SELECT quote_ident(viewname) FROM pg_views \
             WHERE schemaname = 'public' ORDER BY 1",
            &[],
        )
        .await
        .expect("list public views");
    let views: Vec<String> = rows.iter().map(|row| row.get(0)).collect();
    assert!(
        views.len() >= 10,
        "expected the Postgres view chain to exist, got {views:?}"
    );
    for expected in [
        "v_transactions_reportable",
        "v_transactions_cashbasis",
        "v_card_summary",
        "v_card_open_now",
        "v_cashflow",
        "v_monthly_spend",
    ] {
        assert!(
            views.iter().any(|view| view == expected),
            "missing view {expected} in {views:?}"
        );
    }

    for view in &views {
        let quoted = view.replace('"', "\"\"");
        let sql = format!("SELECT * FROM \"{quoted}\" LIMIT 1");
        client
            .query(&sql, &[])
            .await
            .unwrap_or_else(|err| panic!("view {view} failed SELECT: {err}"));
    }

    drop(client);
    connection_task.abort();
    let _ = connection_task.await;
    drop(store);
    drop(cluster);
}

#[tokio::test(flavor = "current_thread")]
async fn postgres_migrations_split_and_receipt_tables_match_bigquery_columns() {
    let cluster = PostgresCluster::start().expect("start throwaway Postgres cluster");
    let store = PostgresStore::new(cluster.url()).expect("create PostgresStore");
    let paths = migration_paths("postgres");
    apply_tree_once(&store, &paths, 1).await;
    apply_tree_once(&store, &paths, 2).await;

    let (client, connection) = tokio_postgres::connect(cluster.url(), tokio_postgres::NoTls)
        .await
        .expect("connect to throwaway Postgres cluster");
    let connection_task = tokio::spawn(async move {
        let _ = connection.await;
    });

    let expected_tables: [TableSpec; 4] = [
        (
            "transaction_splits",
            "split_id",
            &[
                ("split_id", "text", "NO"),
                ("parent_transaction_id", "text", "NO"),
                ("payload_hash", "text", "NO"),
                ("status", "text", "NO"),
                ("source", "text", "NO"),
                ("notes", "text", "YES"),
                ("actor_id", "text", "NO"),
                ("idempotency_key", "text", "NO"),
                ("metadata_json", "jsonb", "NO"),
                ("created_at", "timestamp with time zone", "NO"),
                ("updated_at", "timestamp with time zone", "NO"),
            ],
        ),
        (
            "transaction_split_lines",
            "split_line_id",
            &[
                ("split_line_id", "text", "NO"),
                ("split_id", "text", "NO"),
                ("parent_transaction_id", "text", "NO"),
                ("line_index", "bigint", "NO"),
                ("description", "text", "NO"),
                ("amount", "numeric", "NO"),
                ("category_id", "text", "YES"),
                ("category_source", "text", "NO"),
                ("context", "text", "YES"),
                ("status", "text", "NO"),
                ("actor_id", "text", "NO"),
                ("idempotency_key", "text", "NO"),
                ("metadata_json", "jsonb", "NO"),
                ("created_at", "timestamp with time zone", "NO"),
                ("updated_at", "timestamp with time zone", "NO"),
            ],
        ),
        (
            "split_review_policies",
            "policy_id",
            &[
                ("policy_id", "text", "NO"),
                ("name", "text", "NO"),
                ("match_type", "text", "NO"),
                ("match_value", "text", "NO"),
                ("min_abs_amount", "numeric", "YES"),
                ("status", "text", "NO"),
                ("actor_id", "text", "NO"),
                ("idempotency_key", "text", "NO"),
                ("metadata_json", "jsonb", "NO"),
                ("created_at", "timestamp with time zone", "NO"),
                ("updated_at", "timestamp with time zone", "NO"),
            ],
        ),
        (
            "receipt_items",
            "receipt_item_id",
            &[
                ("receipt_item_id", "text", "NO"),
                ("parent_transaction_id", "text", "NO"),
                ("split_id", "text", "YES"),
                ("split_line_id", "text", "YES"),
                ("item_index", "bigint", "NO"),
                ("description", "text", "NO"),
                ("quantity", "numeric", "YES"),
                ("unit", "text", "YES"),
                ("unit_price", "numeric", "YES"),
                ("total_price", "numeric", "YES"),
                ("code", "text", "YES"),
                ("store_name", "text", "YES"),
                ("status", "text", "NO"),
                ("actor_id", "text", "NO"),
                ("idempotency_key", "text", "NO"),
                ("metadata_json", "jsonb", "NO"),
                ("created_at", "timestamp with time zone", "NO"),
                ("updated_at", "timestamp with time zone", "NO"),
            ],
        ),
    ];

    for (table, expected_pk, expected_columns) in expected_tables {
        let rows = client
            .query(
                "SELECT column_name, data_type, is_nullable
                 FROM information_schema.columns
                 WHERE table_schema = 'public' AND table_name = $1
                 ORDER BY ordinal_position",
                &[&table],
            )
            .await
            .unwrap_or_else(|err| panic!("list columns for {table}: {err}"));
        let actual: Vec<(String, String, String)> = rows
            .iter()
            .map(|row| (row.get(0), row.get(1), row.get(2)))
            .collect();
        let expected: Vec<(String, String, String)> = expected_columns
            .iter()
            .map(|(name, data_type, nullable)| {
                (
                    (*name).to_string(),
                    (*data_type).to_string(),
                    (*nullable).to_string(),
                )
            })
            .collect();
        assert_eq!(actual, expected, "columns for {table}");

        let pk_rows = client
            .query(
                "SELECT kcu.column_name
                 FROM information_schema.table_constraints tc
                 JOIN information_schema.key_column_usage kcu
                   ON kcu.constraint_schema = tc.constraint_schema
                  AND kcu.constraint_name = tc.constraint_name
                 WHERE tc.constraint_type = 'PRIMARY KEY'
                   AND tc.table_schema = 'public'
                   AND tc.table_name = $1
                 ORDER BY kcu.ordinal_position",
                &[&table],
            )
            .await
            .unwrap_or_else(|err| panic!("list primary key for {table}: {err}"));
        let pk: Vec<String> = pk_rows.iter().map(|row| row.get(0)).collect();
        assert_eq!(pk, [expected_pk.to_string()], "primary key for {table}");
    }

    let expected_foreign_keys: [ForeignKeyTableSpec; 4] = [
        (
            "transaction_splits",
            &[("parent_transaction_id", "transactions", "transaction_id")],
        ),
        (
            "transaction_split_lines",
            &[
                ("parent_transaction_id", "transactions", "transaction_id"),
                ("split_id", "transaction_splits", "split_id"),
            ],
        ),
        ("split_review_policies", &[]),
        (
            "receipt_items",
            &[
                ("parent_transaction_id", "transactions", "transaction_id"),
                ("split_id", "transaction_splits", "split_id"),
                ("split_line_id", "transaction_split_lines", "split_line_id"),
            ],
        ),
    ];

    for (table, expected_fks) in expected_foreign_keys {
        let rows = client
            .query(
                "SELECT kcu.column_name, ccu.table_name, ccu.column_name
                 FROM information_schema.table_constraints tc
                 JOIN information_schema.key_column_usage kcu
                   ON kcu.constraint_schema = tc.constraint_schema
                  AND kcu.constraint_name = tc.constraint_name
                 JOIN information_schema.constraint_column_usage ccu
                   ON ccu.constraint_schema = tc.constraint_schema
                  AND ccu.constraint_name = tc.constraint_name
                 WHERE tc.constraint_type = 'FOREIGN KEY'
                   AND tc.table_schema = 'public'
                   AND tc.table_name = $1
                 ORDER BY kcu.column_name, ccu.table_name, ccu.column_name",
                &[&table],
            )
            .await
            .unwrap_or_else(|err| panic!("list foreign keys for {table}: {err}"));
        let actual: Vec<(String, String, String)> = rows
            .iter()
            .map(|row| (row.get(0), row.get(1), row.get(2)))
            .collect();
        let expected: Vec<(String, String, String)> = expected_fks
            .iter()
            .map(|(column, target_table, target_column)| {
                (
                    (*column).to_string(),
                    (*target_table).to_string(),
                    (*target_column).to_string(),
                )
            })
            .collect();
        assert_eq!(actual, expected, "foreign keys for {table}");
    }

    drop(client);
    connection_task.abort();
    let _ = connection_task.await;
    drop(store);
    drop(cluster);
}
