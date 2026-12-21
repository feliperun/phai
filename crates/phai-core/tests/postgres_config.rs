use phai_core::config::{AppConfig, ConfigPaths};
use phai_core::storage::open_store;
use serial_test::serial;
use std::fs;
use std::path::Path;
use tempfile::TempDir;

fn test_paths(root: &Path) -> ConfigPaths {
    let config_dir = root.join("cfg");
    let data_dir = root.join("data");
    let paths = ConfigPaths {
        config_dir,
        data_dir,
        config_file: root.join("cfg").join("config.toml"),
    };
    paths.ensure().unwrap();
    paths
}

fn clear_database_url_env() {
    unsafe {
        std::env::remove_var("PHAI_DATABASE_URL");
    }
}

#[test]
#[serial]
fn postgres_config_loads_a_config_with_database_url() {
    clear_database_url_env();
    let tmp = TempDir::new().unwrap();
    let paths = test_paths(tmp.path());
    let url = "postgres://synthetic:pass@localhost:5432/phai_config";
    fs::write(
        &paths.config_file,
        format!("version = 1\nactor_id = \"synthetic-actor\"\ndatabase_url = \"{url}\"\n"),
    )
    .unwrap();

    let loaded = AppConfig::load(&paths).unwrap();
    assert_eq!(loaded.actor_id, "synthetic-actor");
    assert_eq!(loaded.database_url.as_deref(), Some(url));
    assert_eq!(loaded.effective_database_url().as_deref(), Some(url));
}

#[test]
#[serial]
fn postgres_config_env_database_url_overrides_file_value() {
    clear_database_url_env();
    let tmp = TempDir::new().unwrap();
    let paths = test_paths(tmp.path());
    let file_url = "postgres://file:filepass@localhost:5432/filedb";
    let env_url = "postgres://env:envpass@localhost:5432/envdb";
    fs::write(
        &paths.config_file,
        format!("version = 1\nactor_id = \"synthetic-actor\"\ndatabase_url = \"{file_url}\"\n"),
    )
    .unwrap();

    unsafe {
        std::env::set_var("PHAI_DATABASE_URL", env_url);
    }
    let loaded = AppConfig::load(&paths).unwrap();
    clear_database_url_env();

    assert_eq!(loaded.database_url.as_deref(), Some(env_url));
    assert_eq!(loaded.effective_database_url().as_deref(), Some(env_url));
    let masked = loaded.masked_database_url().expect("masked database url");
    assert!(masked.contains("env:***@"), "{masked}");
    assert!(!masked.contains("envpass"), "{masked}");
}

#[tokio::test]
#[serial]
async fn postgres_config_without_database_url_fails_with_setup_hint() {
    clear_database_url_env();
    let tmp = TempDir::new().unwrap();
    let paths = test_paths(tmp.path());
    fs::write(
        &paths.config_file,
        "version = 1\nactor_id = \"synthetic-actor\"\n",
    )
    .unwrap();

    let loaded = AppConfig::load(&paths).unwrap();
    assert_eq!(loaded.effective_database_url(), None);
    let err = open_store(&loaded)
        .await
        .err()
        .expect("open_store must fail without a database_url")
        .to_string();
    assert!(err.contains("database_url"), "{err}");
    assert!(err.contains("PHAI_DATABASE_URL"), "{err}");
    assert!(err.contains("config.toml"), "{err}");
}
