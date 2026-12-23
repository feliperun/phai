#![cfg(feature = "test-support")]

use phai_core::test_support::postgres::PostgresCluster;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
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
CREATE TABLE rules (
    id BIGSERIAL PRIMARY KEY,
    updated_at TIMESTAMPTZ NOT NULL,
    body TEXT NOT NULL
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
INSERT INTO rules (updated_at, body)
VALUES ('2026-01-01T00:00:00Z', 'synthetic rule');
INSERT INTO transactions (updated_at, amount, description)
VALUES ('2026-01-01T00:00:00Z', 12.34, 'synthetic transaction');
INSERT INTO forecast (updated_at, amount)
VALUES ('2026-01-01T00:00:00Z', 56.78);
"#,
    );
}

const SNAPSHOT_QUERIES: [(&str, &str); 3] = [
    (
        "rules",
        "SELECT id, to_char(updated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"'), body FROM rules ORDER BY id",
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
fn neon_push_refuses_a_rule_edited_only_on_the_copy() {
    let source = PostgresCluster::start().expect("source cluster should start");
    let copy = PostgresCluster::start().expect("copy cluster should start");
    migrate_source(&source);
    assert!(run_push(source.bindir(), source.url(), copy.url())
        .status
        .success());

    psql(
        &copy,
        "UPDATE rules SET updated_at = '2026-03-01T00:00:00Z', body = 'edited' WHERE id = 1;",
    );
    let refused = run_push(source.bindir(), source.url(), copy.url());

    assert_eq!(refused.status.code(), Some(3));
    assert!(snapshot(&copy).contains("edited"));
}

#[test]
fn neon_push_stops_when_the_copy_cannot_be_checked() {
    let source = PostgresCluster::start().expect("source cluster should start");
    let copy = PostgresCluster::start().expect("copy cluster should start");
    migrate_source(&source);
    let tools = tempfile::tempdir().expect("tempdir");
    let log = tools.path().join("restored");
    // Every psql call against the copy fails, except the identity query.
    fs::write(
        tools.path().join("psql"),
        format!(
            "#!/usr/bin/env bash\nif [[ \"$*\" == *'{}'* && \"$*\" != *current_database* ]]; then exit 2; fi\nexec '{}' \"$@\"\n",
            copy.url(),
            source.bindir().join("psql").display()
        ),
    )
    .expect("psql stub");
    fs::write(
        tools.path().join("pg_restore"),
        format!("#!/usr/bin/env bash\ntouch '{}'\n", log.display()),
    )
    .expect("pg_restore stub");
    for tool in ["psql", "pg_restore"] {
        fs::set_permissions(tools.path().join(tool), fs::Permissions::from_mode(0o755))
            .expect("chmod stub");
    }
    let pg_dump = tools.path().join("pg_dump");
    std::os::unix::fs::symlink(source.bindir().join("pg_dump"), pg_dump).expect("pg_dump link");

    let stopped = run_push(tools.path(), source.url(), copy.url());

    assert!(!stopped.status.success());
    assert!(!log.exists(), "an unchecked copy must not be overwritten");
}

#[test]
fn neon_push_refuses_an_empty_source() {
    let source = PostgresCluster::start().expect("source cluster should start");
    let copy = PostgresCluster::start().expect("copy cluster should start");
    migrate_source(&copy);
    let before = snapshot(&copy);

    let refused = run_push(source.bindir(), source.url(), copy.url());

    assert_eq!(refused.status.code(), Some(2));
    assert_eq!(snapshot(&copy), before);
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
