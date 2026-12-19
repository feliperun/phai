use phai_core::storage::postgres::PostgresStore;
use phai_core::storage::FinanceStore;
use phai_core::test_support::postgres::PostgresCluster;
use std::fs;
use std::path::{Path, PathBuf};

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
    assert_eq!(
        postgres_prefixes, sqlite_prefixes,
        "Postgres and SQLite migration prefixes must correspond"
    );
    assert_eq!(postgres_prefixes.first().map(String::as_str), Some("001"));
    assert_eq!(postgres_prefixes.last().map(String::as_str), Some("043"));
    for expected in ["041", "042", "043"] {
        assert!(
            postgres_prefixes.iter().any(|prefix| prefix == expected),
            "missing Postgres migration prefix {expected}"
        );
    }
}

#[tokio::test(flavor = "current_thread")]
async fn postgres_migrations_full_tree_applies_twice() {
    let cluster = PostgresCluster::start().expect("start throwaway Postgres cluster");
    let store = PostgresStore::new(cluster.url()).expect("create PostgresStore");
    let paths = migration_paths("postgres");
    assert_eq!(paths.len(), 43, "expected migrations 001 through 043");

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
