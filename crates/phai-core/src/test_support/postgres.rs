//! Private, temporary PostgreSQL cluster for integration tests.
//!
//! The cluster lives in a [`tempfile::TempDir`], listens on a free loopback TCP
//! port, trusts local connections as `postgres`, and exposes a connection URL
//! pointing at a freshly created database. Dropping the returned
//! [`PostgresCluster`] stops the server with `pg_ctl -m immediate stop` and
//! removes the temporary directory, including while unwinding from a panic.

use anyhow::{anyhow, Context, Result};
use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use tempfile::{Builder, TempDir};

/// Database created inside the temporary cluster and targeted by [`PostgresCluster::url`].
pub const DEFAULT_DATABASE: &str = "phai_test";

/// A running, private PostgreSQL cluster tied to the lifetime of this guard.
pub struct PostgresCluster {
    bindir: PathBuf,
    workdir: Option<TempDir>,
    data_dir: PathBuf,
    socket_dir: PathBuf,
    port: u16,
    database: String,
    url: String,
}

impl PostgresCluster {
    /// Start a temporary cluster with a freshly created [`DEFAULT_DATABASE`].
    pub fn start() -> Result<Self> {
        Self::start_with_database(DEFAULT_DATABASE)
    }

    /// Alias for [`Self::start`].
    pub fn new() -> Result<Self> {
        Self::start()
    }

    /// Start a temporary cluster and create `database` inside it.
    pub fn start_with_database(database: &str) -> Result<Self> {
        if database.is_empty()
            || !database
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            return Err(anyhow!(
                "invalid PostgreSQL database name {database:?}: use ASCII letters, digits or '_'"
            ));
        }

        let bindir = resolve_pg_bindir()?;
        let workdir = temp_dir()?;
        let socket_dir = workdir.path().to_path_buf();
        let data_dir = socket_dir.join("data");
        let log_path = socket_dir.join("postgres.log");
        let port = free_port()?;

        let mut cluster = Self {
            bindir,
            workdir: Some(workdir),
            data_dir,
            socket_dir,
            port,
            database: database.to_string(),
            url: String::new(),
        };

        cluster.run_initdb()?;
        cluster.start_postmaster(&log_path)?;
        cluster.create_database()?;
        cluster.url =
            format!("postgres://postgres@127.0.0.1:{}/{database}", cluster.port);
        Ok(cluster)
    }

    /// Connection URL for the fresh database, e.g.
    /// `postgres://postgres@127.0.0.1:54321/phai_test`.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Alias for [`Self::url`].
    pub fn connection_url(&self) -> &str {
        self.url()
    }

    /// Loopback host the server listens on.
    pub fn host(&self) -> &str {
        "127.0.0.1"
    }

    /// TCP port the server listens on.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Name of the fresh database targeted by [`Self::url`].
    pub fn database(&self) -> &str {
        &self.database
    }

    /// Directory holding the PostgreSQL binaries (`initdb`, `pg_ctl`, `psql`).
    pub fn bindir(&self) -> &Path {
        &self.bindir
    }

    /// Cluster data directory (`PGDATA`). Kept for assertions after the guard
    /// has been dropped and the directory removed.
    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    /// Temporary working directory containing `data`, the socket directory and
    /// the server log.
    pub fn workdir(&self) -> Option<&Path> {
        self.workdir.as_ref().map(TempDir::path)
    }

    /// Stop the cluster and remove its temporary directory explicitly.
    ///
    /// Idempotent; [`Drop`] calls the same path automatically.
    pub fn stop(&mut self) {
        self.stop_cluster();
    }

    /// Resolve the PostgreSQL binary directory.
    ///
    /// Order: `PHAI_TEST_PG_BIN`, then `initdb` on `PATH`, then
    /// `pg_config --bindir`.
    pub fn resolve_bindir() -> Result<PathBuf> {
        resolve_pg_bindir()
    }

    /// Bind a loopback listener to port 0 and return the selected port.
    pub fn free_port() -> Result<u16> {
        free_port()
    }

    fn run_initdb(&self) -> Result<()> {
        let output = Command::new(self.bindir.join("initdb"))
            .arg("-D")
            .arg(&self.data_dir)
            .args([
                "-U",
                "postgres",
                "-A",
                "trust",
                "--no-sync",
                "--no-locale",
                "-E",
                "UTF8",
            ])
            .env("LC_ALL", "C")
            .output()
            .with_context(|| {
                format!(
                    "failed to run initdb from {}",
                    self.bindir.join("initdb").display()
                )
            })?;
        if !output.status.success() {
            return Err(anyhow!(
                "initdb failed ({}) for {}:\nstdout: {}\nstderr: {}",
                output.status,
                self.data_dir.display(),
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr),
            ));
        }
        Ok(())
    }

    fn start_postmaster(&self, log_path: &Path) -> Result<()> {
        // `-k` keeps the Unix socket inside the temporary directory and
        // `listen_addresses` restricts TCP to loopback. LC_ALL=C is inherited
        // by postgres itself; macOS refuses to start otherwise.
        let server_options = format!(
            "-p {} -k {} -c listen_addresses=127.0.0.1",
            self.port,
            self.socket_dir.display()
        );
        let output = Command::new(self.bindir.join("pg_ctl"))
            .arg("-D")
            .arg(&self.data_dir)
            .arg("-l")
            .arg(log_path)
            .arg("-w")
            .arg("-o")
            .arg(server_options)
            .arg("start")
            .env("LC_ALL", "C")
            .output()
            .with_context(|| {
                format!("failed to run pg_ctl from {}", self.bindir.display())
            })?;
        if !output.status.success() {
            let log = std::fs::read_to_string(log_path).unwrap_or_default();
            return Err(anyhow!(
                "pg_ctl start failed ({}) for {}:\nstdout: {}\nstderr: {}\nlog: {}",
                output.status,
                self.data_dir.display(),
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr),
                log,
            ));
        }
        Ok(())
    }

    fn create_database(&self) -> Result<()> {
        let output = Command::new(self.bindir.join("psql"))
            .arg("-h")
            .arg("127.0.0.1")
            .arg("-p")
            .arg(self.port.to_string())
            .arg("-U")
            .arg("postgres")
            .args(["-X", "-q", "-v", "ON_ERROR_STOP=1"])
            .arg("-d")
            .arg("postgres")
            .arg("-c")
            .arg(format!("CREATE DATABASE \"{}\"", self.database))
            .env("LC_ALL", "C")
            .output()
            .with_context(|| {
                format!("failed to run psql from {}", self.bindir.display())
            })?;
        if !output.status.success() {
            return Err(anyhow!(
                "failed to create database {} ({}) on port {}:\nstdout: {}\nstderr: {}",
                self.database,
                output.status,
                self.port,
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr),
            ));
        }
        Ok(())
    }

    fn stop_cluster(&mut self) {
        let Some(workdir) = self.workdir.take() else {
            return;
        };
        if self.data_dir.join("postmaster.pid").exists() {
            let _ = Command::new(self.bindir.join("pg_ctl"))
                .arg("-D")
                .arg(&self.data_dir)
                .args(["-m", "immediate", "-w"])
                .arg("stop")
                .env("LC_ALL", "C")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        let _ = std::fs::remove_dir_all(workdir.path());
        drop(workdir);
    }
}

impl Drop for PostgresCluster {
    fn drop(&mut self) {
        self.stop_cluster();
    }
}

/// Resolve the PostgreSQL binary directory.
///
/// Order: `PHAI_TEST_PG_BIN`, then `initdb` on `PATH`, then
/// `pg_config --bindir`. The directory must contain an executable `initdb`.
pub fn resolve_pg_bindir() -> Result<PathBuf> {
    if let Some(dir) = std::env::var_os("PHAI_TEST_PG_BIN") {
        let candidate = PathBuf::from(dir);
        if is_executable(&candidate.join("initdb")) {
            return Ok(candidate);
        }
    }

    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            if is_executable(&dir.join("initdb")) {
                return Ok(dir);
            }
        }
    }

    if let Ok(output) = Command::new("pg_config")
        .arg("--bindir")
        .env("LC_ALL", "C")
        .output()
    {
        if output.status.success() {
            let bindir = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if !bindir.is_empty() {
                let candidate = PathBuf::from(bindir);
                if is_executable(&candidate.join("initdb")) {
                    return Ok(candidate);
                }
            }
        }
    }

    Err(anyhow!(
        "initdb not found: set PHAI_TEST_PG_BIN, put it on PATH, or install pg_config"
    ))
}

/// Create a private temporary directory for a test cluster.
pub fn temp_dir() -> Result<TempDir> {
    Builder::new()
        .prefix("phai-pg-")
        .tempdir()
        .context("failed to create temporary directory for PostgreSQL cluster")
}

/// Pick a currently free loopback TCP port using std's socket binding.
pub fn free_port() -> Result<u16> {
    let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
        .context("failed to bind a loopback TCP listener to pick a free port")?;
    let port = listener
        .local_addr()
        .context("failed to read loopback listener address")?
        .port();
    drop(listener);
    Ok(port)
}

fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .map(|meta| meta.is_file() && (meta.permissions().mode() & 0o111 != 0))
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}
