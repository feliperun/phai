#![cfg(feature = "test-support")]

use phai_core::test_support::postgres::{
    free_port, resolve_pg_bindir, PostgresCluster, DEFAULT_DATABASE,
};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn read_postmaster_pid(data_dir: &Path) -> u32 {
    let contents = std::fs::read_to_string(data_dir.join("postmaster.pid"))
        .expect("postmaster.pid should exist while the cluster is running");
    contents
        .lines()
        .next()
        .expect("postmaster.pid should start with a PID line")
        .trim()
        .parse()
        .expect("postmaster.pid first line should be a numeric PID")
}

#[cfg(unix)]
fn pid_alive(pid: u32) -> bool {
    Command::new("kill")
        .arg("-0")
        .arg(pid.to_string())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn pid_alive(_pid: u32) -> bool {
    false
}

fn port_accepts(port: u16) -> bool {
    TcpStream::connect_timeout(
        &SocketAddr::from(([127, 0, 0, 1], port)),
        Duration::from_millis(500),
    )
    .is_ok()
}

#[test]
fn postgres_harness_free_port_is_bindable() {
    let port = free_port().expect("free_port should succeed");
    assert_ne!(port, 0, "allocated port must be nonzero");
    let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], port)))
        .expect("the reported free port should be bindable on loopback");
    assert_eq!(listener.local_addr().unwrap().port(), port);
}

#[test]
fn postgres_harness_resolves_bindir_with_initdb() {
    let bindir = resolve_pg_bindir().expect("PostgreSQL bindir should resolve");
    assert!(
        bindir.join("initdb").is_file(),
        "resolved bindir {:?} should contain initdb",
        bindir
    );
    assert!(
        bindir.join("pg_ctl").is_file(),
        "resolved bindir {:?} should contain pg_ctl",
        bindir
    );
}

#[tokio::test]
async fn postgres_harness_starts_cluster_and_serves_fresh_database() {
    let cluster = PostgresCluster::start().expect("temporary cluster should start");
    assert_eq!(cluster.host(), "127.0.0.1");
    assert!(cluster.port() != 0);
    assert_eq!(cluster.database(), DEFAULT_DATABASE);
    assert!(
        cluster.url().starts_with("postgres://postgres@127.0.0.1:"),
        "unexpected connection URL: {}",
        cluster.url()
    );
    assert!(
        cluster.data_dir().join("postmaster.pid").is_file(),
        "cluster should be running before the guard is dropped"
    );

    let (client, connection) = tokio_postgres::connect(cluster.url(), tokio_postgres::NoTls)
        .await
        .expect("cluster URL should accept a tokio-postgres connection");
    let connection_task = tokio::spawn(async move {
        let _ = connection.await;
    });

    let row = client
        .query_one("SELECT current_database()", &[])
        .await
        .expect("fresh database should answer a query");
    let current_database: String = row.get(0);
    assert_eq!(current_database, DEFAULT_DATABASE);

    drop(client);
    connection_task.abort();
    let _ = connection_task.await;
}

#[test]
fn postgres_harness_drop_stops_cluster_and_removes_dir() {
    let mut cluster = PostgresCluster::start().expect("temporary cluster should start");
    let data_dir = cluster.data_dir().to_path_buf();
    let port = cluster.port();
    let pid = read_postmaster_pid(&data_dir);
    assert!(
        pid_alive(pid),
        "postgres process should be alive before drop"
    );

    cluster.stop();

    assert!(
        !data_dir.exists(),
        "temporary cluster directory {:?} should be removed after drop",
        data_dir
    );
    assert!(
        !pid_alive(pid),
        "postgres process {} for {:?} survived drop",
        pid,
        data_dir
    );
    assert!(
        !port_accepts(port),
        "postgres should no longer accept connections on port {}",
        port
    );
}

#[test]
fn postgres_harness_drop_stops_cluster_on_panic() {
    let captured: Arc<Mutex<Option<(std::path::PathBuf, u16, u32)>>> = Arc::new(Mutex::new(None));
    let captured_in = Arc::clone(&captured);

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let cluster = PostgresCluster::start().expect("temporary cluster should start");
        let data_dir = cluster.data_dir().to_path_buf();
        let port = cluster.port();
        let pid = read_postmaster_pid(&data_dir);
        assert!(
            pid_alive(pid),
            "postgres process should be alive before panic"
        );
        *captured_in.lock().unwrap() = Some((data_dir, port, pid));
        panic!("intentional panic to verify the cluster guard drops cleanly");
    }));

    assert!(result.is_err(), "closure should have panicked");
    let (data_dir, port, pid) = captured
        .lock()
        .unwrap()
        .take()
        .expect("cluster metadata should have been captured before panic");

    assert!(
        !data_dir.exists(),
        "temporary cluster directory {:?} should be removed during panic unwinding",
        data_dir
    );
    assert!(
        !pid_alive(pid),
        "postgres process {} for {:?} survived drop during panic",
        pid,
        data_dir
    );
    assert!(
        !port_accepts(port),
        "postgres should not be listening on port {} after a panicking test",
        port
    );
}
