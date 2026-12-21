#![cfg(feature = "test-support")]

use phai_core::test_support::postgres::PostgresCluster;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn script_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ops/household/phai-neon-push")
}

fn path_with_bindir_first(bindir: &Path) -> std::ffi::OsString {
    let mut dirs = vec![bindir.to_path_buf()];
    if let Some(path) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path));
    }
    std::env::join_paths(dirs).expect("valid PATH")
}

fn psql(cluster: &PostgresCluster, sql: &str) -> String {
    let output = Command::new(cluster.bindir().join("psql"))
        .args(["-X", "-q", "-v", "ON_ERROR_STOP=1", "-At", "-d"])
        .arg(cluster.url())
        .arg("-c")
        .arg(sql)
        .env("LC_ALL", "C")
        .output()
        .expect("psql should run");
    assert!(
        output.status.success(),
        "psql failed: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .expect("psql output should be UTF-8")
        .trim_end()
        .to_string()
}

fn migrate_source(cluster: &PostgresCluster) {
    psql(
        cluster,
        r#"
CREATE TABLE audit_log (
    id BIGSERIAL PRIMARY KEY,
    event_timestamp TIMESTAMPTZ NOT NULL,
    detail TEXT NOT NULL
);
CREATE TABLE transactions (
    id BIGSERIAL PRIMARY KEY,
    updated_at TIMESTAMPTZ NOT NULL,
    amount NUMERIC(18, 2) NOT NULL,
    description TEXT NOT NULL
);
CREATE TABLE forecast (
    id BIGSERIAL PRIMARY KEY,
    updated_at TIMESTAMPTZ NOT NULL,
    amount NUMERIC(18, 2) NOT NULL
);
INSERT INTO audit_log (event_timestamp, detail)
VALUES ('2026-01-01T00:00:00Z', 'synthetic seed');
INSERT INTO transactions (updated_at, amount, description)
VALUES ('2026-01-01T00:00:00Z', 12.34, 'synthetic transaction');
INSERT INTO forecast (updated_at, amount)
VALUES ('2026-01-01T00:00:00Z', 56.78);
"#,
    );
}

const SNAPSHOT_QUERIES: [(&str, &str); 3] = [
    (
        "audit_log",
        "SELECT id, to_char(event_timestamp AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"'), detail FROM audit_log ORDER BY id",
    ),
    (
        "transactions",
        "SELECT id, to_char(updated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"'), amount::text, description FROM transactions ORDER BY id",
    ),
    (
        "forecast",
        "SELECT id, to_char(updated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"'), amount::text FROM forecast ORDER BY id",
    ),
];

fn snapshot(cluster: &PostgresCluster) -> String {
    let mut out = String::new();
    for (table, query) in SNAPSHOT_QUERIES {
        out.push_str(&format!("[{table}]\n"));
        out.push_str(&psql(cluster, query));
        out.push('\n');
    }
    out
}

fn run_push(bindir: &Path, source_url: &str, neon_url: &str) -> Output {
    Command::new("bash")
        .arg(script_path())
        .env("PATH", path_with_bindir_first(bindir))
        .env("SOURCE_URL", source_url)
        .env("NEON_URL", neon_url)
        .env_remove("SOURCE_DB")
        .env("LC_ALL", "C")
        .output()
        .expect("phai-neon-push should run")
}

#[test]
fn neon_push_copies_source_replaces_copy_and_refuses_newer_write() {
    let source = PostgresCluster::start().expect("source cluster should start");
    let copy = PostgresCluster::start().expect("copy cluster should start");
    migrate_source(&source);

    let first = run_push(source.bindir(), source.url(), copy.url());
    assert!(
        first.status.success(),
        "first push should succeed: stdout={} stderr={}",
        String::from_utf8_lossy(&first.stdout),
        String::from_utf8_lossy(&first.stderr)
    );
    assert_eq!(snapshot(&copy), snapshot(&source));

    psql(
        &source,
        "UPDATE transactions SET updated_at = '2026-01-02T00:00:00Z', amount = 99.50 WHERE id = 1;
         INSERT INTO forecast (updated_at, amount) VALUES ('2026-01-02T00:00:00Z', 10.25);",
    );
    let second = run_push(source.bindir(), source.url(), copy.url());
    assert!(
        second.status.success(),
        "second push should succeed: stdout={} stderr={}",
        String::from_utf8_lossy(&second.stdout),
        String::from_utf8_lossy(&second.stderr)
    );
    assert_eq!(snapshot(&copy), snapshot(&source));
    assert!(snapshot(&copy).contains("10.25"));

    psql(
        &copy,
        "UPDATE transactions SET updated_at = '2026-03-01T00:00:00Z', amount = 77.77 WHERE id = 1;",
    );
    let before_refusal = snapshot(&copy);
    let refused = run_push(source.bindir(), source.url(), copy.url());
    assert_eq!(
        refused.status.code(),
        Some(3),
        "newer write on copy should exit 3: stdout={} stderr={}",
        String::from_utf8_lossy(&refused.stdout),
        String::from_utf8_lossy(&refused.stderr)
    );
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("refused"),
        "refusal should be explained: {}",
        String::from_utf8_lossy(&refused.stderr)
    );
    assert_eq!(snapshot(&copy), before_refusal);
}

#[test]
fn neon_push_refuses_equal_source_and_destination_urls() {
    let cluster = PostgresCluster::start().expect("cluster should start");
    let result = run_push(cluster.bindir(), cluster.url(), cluster.url());
    assert!(
        !result.status.success(),
        "equal source and destination must fail: stdout={} stderr={}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(result.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("same database"),
        "refusal should name the equal database: {}",
        String::from_utf8_lossy(&result.stderr)
    );
}
