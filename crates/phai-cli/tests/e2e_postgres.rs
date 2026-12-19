use assert_cmd::prelude::*;
use chrono::{Datelike, Months, Utc};
use phai_core::test_support::postgres::PostgresCluster;
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

fn cargo_bin() -> Command {
    Command::cargo_bin("phai").expect("phai binary")
}

fn envs<'a>(cmd: &'a mut Command, config_dir: &Path, data_dir: &Path) -> &'a mut Command {
    cmd.env("FINANCE_OS_CONFIG_DIR", config_dir)
        .env("FINANCE_OS_DATA_DIR", data_dir)
        .env("FINANCE_OS_NO_AUTO_UPDATE", "1")
        .env_remove("ANTHROPIC_API_KEY")
        .env_remove("ANTHROPIC_AUTH_TOKEN")
        .env_remove("OPENAI_API_KEY")
        .env_remove("DEEPSEEK_API_KEY")
        .env_remove("OLLAMA_BASE_URL")
}

fn write_file(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent");
    }
    fs::write(path, content).expect("write file");
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root")
}

fn month_ref_from_today(n: i64) -> String {
    let today = Utc::now().date_naive();
    let shifted = today
        .checked_add_months(Months::new(n as u32))
        .expect("month shift");
    shifted.format("%Y-%m").to_string()
}

fn day_in_month_offset(months_back: u32) -> String {
    let today = Utc::now().date_naive();
    today
        .checked_sub_months(Months::new(months_back))
        .expect("month subtraction")
        .with_day(1)
        .expect("first day of month")
        .format("%Y-%m-%d")
        .to_string()
}

fn is_timestamp_key(key: &str) -> bool {
    matches!(
        key,
        "created_at"
            | "updated_at"
            | "promoted_at"
            | "realized_at"
            | "enrichment_attempted_at"
            | "event_timestamp"
            | "generated_at"
            | "applied_at"
            | "fetched_at"
    )
}

fn sanitize_string(value: &str) -> String {
    for prefix in [
        "scn-",
        "chg-",
        "scenario-",
        "installment-",
        "budget_",
        "forecast_",
        "snap-",
        "cob-",
    ] {
        if value.starts_with(prefix) {
            return format!("<{prefix}id>");
        }
    }
    value.to_string()
}

fn sanitize_json(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (key, value) in map {
                if is_timestamp_key(&key) || key == "idempotency_key" {
                    continue;
                }
                let value = match value {
                    Value::String(text) => Value::String(sanitize_string(&text)),
                    other => sanitize_json(other),
                };
                out.insert(key, value);
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.into_iter().map(sanitize_json).collect()),
        Value::String(text) => Value::String(sanitize_string(&text)),
        other => other,
    }
}

fn normalize_output(stdout: &str) -> String {
    let trimmed = stdout.trim();
    match serde_json::from_str::<Value>(trimmed) {
        Ok(value) => serde_json::to_string(&sanitize_json(value)).expect("sanitized json"),
        Err(_) => trimmed.to_string(),
    }
}

fn run_ok(config_dir: &Path, data_dir: &Path, configure: impl FnOnce(&mut Command)) {
    let mut cmd = cargo_bin();
    configure(&mut cmd);
    let output = envs(&mut cmd, config_dir, data_dir)
        .output()
        .expect("run command");
    assert!(
        output.status.success(),
        "command failed: stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn capture(
    outputs: &mut BTreeMap<String, String>,
    label: &str,
    config_dir: &Path,
    data_dir: &Path,
    configure: impl FnOnce(&mut Command),
) -> String {
    let mut cmd = cargo_bin();
    configure(&mut cmd);
    let output = envs(&mut cmd, config_dir, data_dir)
        .output()
        .unwrap_or_else(|err| panic!("{label}: failed to run command: {err}"));
    assert!(
        output.status.success(),
        "{label} failed: stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).expect("utf8 stdout");
    outputs.insert(label.to_string(), normalize_output(&stdout));
    stdout
}

fn seed_fixture_sync(root: &Path, config_dir: &Path, data_dir: &Path) {
    let pluggy_config = root.join("pluggy-config.json");
    write_file(
        &pluggy_config,
        r#"{
  "syncStartDate": "2026-03-01",
  "accounts": [
    { "id": "primary_checking", "pluggyAccountId": "fixture-checking" },
    { "id": "shared_credit", "pluggyAccountId": "fixture-credit" }
  ]
}"#,
    );

    let accounts_csv = root.join("contas.csv");
    write_file(
        &accounts_csv,
        "id,owner,type,bank,label,pluggy_account_id,pluggy_item_id,billing_closing_day,billing_due_day\nprimary_checking,primary,checking,fintech,Primary Checking,fixture-checking,item-1,,\nshared_credit,secondary,credit,fintech,Shared Credit Card,fixture-credit,item-2,3,10\n",
    );

    let fixture_path = repo_root().join("examples/pluggy_fixture.json");
    let mut cmd = cargo_bin();
    cmd.arg("sync")
        .arg("pluggy")
        .arg("--pluggy-config")
        .arg(&pluggy_config)
        .arg("--accounts-csv")
        .arg(&accounts_csv)
        .arg("--fixture")
        .arg(&fixture_path)
        .arg("--to")
        .arg("2026-03-31");
    let output = envs(&mut cmd, config_dir, data_dir)
        .output()
        .expect("run fixture sync");
    assert!(
        output.status.success(),
        "fixture sync failed: stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("- transactions: 4"),
        "unexpected sync output:\n{stdout}"
    );
}

fn run_backend(
    root: &Path,
    backend: &str,
    database_url: Option<&str>,
    month0: &str,
    month1: &str,
    month2: &str,
) -> BTreeMap<String, String> {
    let config_dir = root.join("config");
    let data_dir = root.join("data");
    let mut outputs = BTreeMap::new();

    run_ok(&config_dir, &data_dir, |cmd| {
        cmd.arg("auth")
            .arg("setup")
            .arg("--backend")
            .arg(backend)
            .arg("--actor-id")
            .arg("test-actor");
        if let Some(url) = database_url {
            cmd.arg("--database-url").arg(url);
        }
    });
    run_ok(&config_dir, &data_dir, |cmd| {
        cmd.arg("admin").arg("migrate");
    });
    seed_fixture_sync(root, &config_dir, &data_dir);

    // Manual transaction upserts and anatomy edits.
    capture(
        &mut outputs,
        "tx_upsert_manual_checking",
        &config_dir,
        &data_dir,
        |cmd| {
            cmd.arg("tx")
                .arg("upsert-manual")
                .arg("--transaction-id")
                .arg("manual-checking-001")
                .arg("--account-id")
                .arg("primary_checking")
                .arg("--date")
                .arg("2026-03-27")
                .arg("--description")
                .arg("Exame Laboratorio")
                .arg("--amount=-120.00");
        },
    );
    capture(
        &mut outputs,
        "tx_upsert_manual_card",
        &config_dir,
        &data_dir,
        |cmd| {
            cmd.arg("tx")
                .arg("upsert-manual")
                .arg("--transaction-id")
                .arg("manual-card-001")
                .arg("--account-id")
                .arg("shared_credit")
                .arg("--date")
                .arg("2026-03-27")
                .arg("--description")
                .arg("Farmacia Cartao")
                .arg("--amount=-87.45")
                .arg("--payment-status")
                .arg("pending");
        },
    );
    capture(
        &mut outputs,
        "tx_categorize",
        &config_dir,
        &data_dir,
        |cmd| {
            cmd.arg("tx")
                .arg("categorize")
                .arg("--transaction-id")
                .arg("manual-checking-001")
                .arg("--category")
                .arg("Saude")
                .arg("--subcategory")
                .arg("Exames")
                .arg("--context")
                .arg("Exame de rotina");
        },
    );
    capture(
        &mut outputs,
        "tx_set_context",
        &config_dir,
        &data_dir,
        |cmd| {
            cmd.arg("tx")
                .arg("set-context")
                .arg("--transaction-id")
                .arg("manual-checking-001")
                .arg("--context")
                .arg("Exame de rotina anual");
        },
    );
    capture(
        &mut outputs,
        "tx_set_anatomy",
        &config_dir,
        &data_dir,
        |cmd| {
            cmd.arg("tx")
                .arg("set-anatomy")
                .arg("--transaction-id")
                .arg("pluggy-fixture-001")
                .arg("--description")
                .arg("Compra mensal de mercado")
                .arg("--merchant-name")
                .arg("Mercado Exemplo")
                .arg("--purpose")
                .arg("Reposição da cozinha");
        },
    );
    capture(
        &mut outputs,
        "tx_list_context",
        &config_dir,
        &data_dir,
        |cmd| {
            cmd.arg("tx").arg("list-context").arg("--json");
        },
    );
    capture(
        &mut outputs,
        "tx_find_manual",
        &config_dir,
        &data_dir,
        |cmd| {
            cmd.arg("tx")
                .arg("find")
                .arg("--query")
                .arg("Exame Laboratorio")
                .arg("--json");
        },
    );
    capture(
        &mut outputs,
        "tx_find_fixture_human",
        &config_dir,
        &data_dir,
        |cmd| {
            cmd.arg("tx")
                .arg("find")
                .arg("--query")
                .arg("Compra mensal de mercado");
        },
    );

    // Rules.
    capture(
        &mut outputs,
        "rule_upsert_farmacia",
        &config_dir,
        &data_dir,
        |cmd| {
            cmd.arg("rule")
                .arg("upsert")
                .arg("--rule-id")
                .arg("farmacia_rule")
                .arg("--body")
                .arg("if description contains farmacia then category saude:farmacia");
        },
    );
    capture(
        &mut outputs,
        "rule_upsert_disabled",
        &config_dir,
        &data_dir,
        |cmd| {
            cmd.arg("rule")
                .arg("upsert")
                .arg("--rule-id")
                .arg("disabled_rule")
                .arg("--body")
                .arg("if description contains farmacia then category saude:farmacia")
                .arg("--status")
                .arg("disabled");
        },
    );
    capture(
        &mut outputs,
        "rule_list_active",
        &config_dir,
        &data_dir,
        |cmd| {
            cmd.arg("rule").arg("list").arg("--json");
        },
    );
    capture(
        &mut outputs,
        "rule_list_all",
        &config_dir,
        &data_dir,
        |cmd| {
            cmd.arg("rule")
                .arg("list")
                .arg("--status")
                .arg("all")
                .arg("--json");
        },
    );
    capture(
        &mut outputs,
        "rule_inspect",
        &config_dir,
        &data_dir,
        |cmd| {
            cmd.arg("rule")
                .arg("inspect")
                .arg("--rule-id")
                .arg("farmacia_rule")
                .arg("--json");
        },
    );

    // Budgets.
    run_ok(&config_dir, &data_dir, |cmd| {
        cmd.arg("budget")
            .arg("upsert")
            .arg("--category-id")
            .arg("alimentacao:mercado")
            .arg("--month")
            .arg("2026-03")
            .arg("--amount")
            .arg("500.00")
            .arg("--alert-threshold-pct")
            .arg("80");
    });
    run_ok(&config_dir, &data_dir, |cmd| {
        cmd.arg("budget")
            .arg("upsert")
            .arg("--category-id")
            .arg("saude:exames")
            .arg("--amount")
            .arg("100.00")
            .arg("--alert-threshold-pct")
            .arg("80");
    });
    run_ok(&config_dir, &data_dir, |cmd| {
        cmd.arg("budget")
            .arg("upsert")
            .arg("--category-id")
            .arg("transporte")
            .arg("--amount")
            .arg("200.00")
            .arg("--alert-threshold-pct")
            .arg("70");
    });
    run_ok(&config_dir, &data_dir, |cmd| {
        cmd.arg("budget")
            .arg("upsert")
            .arg("--category-id")
            .arg("alimentacao:mercado")
            .arg("--month")
            .arg("2026-03")
            .arg("--amount")
            .arg("650.00")
            .arg("--alert-threshold-pct")
            .arg("85");
    });
    capture(&mut outputs, "budget_list", &config_dir, &data_dir, |cmd| {
        cmd.arg("budget").arg("list").arg("--json");
    });
    capture(
        &mut outputs,
        "budget_list_month",
        &config_dir,
        &data_dir,
        |cmd| {
            cmd.arg("budget")
                .arg("list")
                .arg("--month")
                .arg("2026-03")
                .arg("--json");
        },
    );

    // Forecast upserts, installment chain and forecast scenarios.
    capture(
        &mut outputs,
        "forecast_upsert_mercado",
        &config_dir,
        &data_dir,
        |cmd| {
            cmd.arg("forecast")
                .arg("upsert")
                .arg("--forecast-id")
                .arg("mercado_planejado")
                .arg("--date")
                .arg("2026-03-30")
                .arg("--description")
                .arg("Mercado planejado")
                .arg("--amount")
                .arg("200.00")
                .arg("--category")
                .arg("Alimentacao")
                .arg("--subcategory")
                .arg("Mercado")
                .arg("--account-id")
                .arg("primary_checking")
                .arg("--status")
                .arg("ativo");
        },
    );
    capture(
        &mut outputs,
        "forecast_upsert_aluguel",
        &config_dir,
        &data_dir,
        |cmd| {
            cmd.arg("forecast")
                .arg("upsert")
                .arg("--forecast-id")
                .arg("aluguel_abril")
                .arg("--date")
                .arg("2026-04-10")
                .arg("--description")
                .arg("Aluguel abril")
                .arg("--amount")
                .arg("1500.00")
                .arg("--category")
                .arg("Moradia")
                .arg("--subcategory")
                .arg("Aluguel")
                .arg("--account-id")
                .arg("primary_checking")
                .arg("--status")
                .arg("ativo");
        },
    );
    capture(
        &mut outputs,
        "forecast_upsert_plano_mes1",
        &config_dir,
        &data_dir,
        |cmd| {
            cmd.arg("forecast")
                .arg("upsert")
                .arg("--forecast-id")
                .arg("plano_mes1")
                .arg("--date")
                .arg(format!("{month1}-15"))
                .arg("--description")
                .arg("Plano mes 1")
                .arg("--amount")
                .arg("-350.00")
                .arg("--category")
                .arg("Moradia")
                .arg("--account-id")
                .arg("primary_checking")
                .arg("--status")
                .arg("ativo");
        },
    );
    capture(
        &mut outputs,
        "forecast_upsert_plano_mes2",
        &config_dir,
        &data_dir,
        |cmd| {
            cmd.arg("forecast")
                .arg("upsert")
                .arg("--forecast-id")
                .arg("plano_mes2")
                .arg("--date")
                .arg(format!("{month2}-15"))
                .arg("--description")
                .arg("Plano mes 2")
                .arg("--amount")
                .arg("-400.00")
                .arg("--category")
                .arg("Moradia")
                .arg("--account-id")
                .arg("primary_checking")
                .arg("--status")
                .arg("ativo");
        },
    );
    for (n, months_back) in [(1_u32, 2_u32), (2, 1), (3, 0)] {
        let date = day_in_month_offset(months_back);
        run_ok(&config_dir, &data_dir, |cmd| {
            cmd.arg("tx")
                .arg("upsert-manual")
                .arg("--transaction-id")
                .arg(format!("inst-parcel-{n:02}"))
                .arg("--account-id")
                .arg("shared_credit")
                .arg("--date")
                .arg(&date)
                .arg("--description")
                .arg(format!("Loja Exemplo Sofa {n}/12"))
                .arg("--amount=-300.00");
        });
    }
    capture(
        &mut outputs,
        "forecast_refresh_installments",
        &config_dir,
        &data_dir,
        |cmd| {
            cmd.arg("forecast").arg("refresh-installments").arg("--raw");
        },
    );
    capture(
        &mut outputs,
        "forecast_scenario",
        &config_dir,
        &data_dir,
        |cmd| {
            cmd.arg("forecast")
                .arg("scenario")
                .arg("--amount=-500")
                .arg("--description")
                .arg("hypothetical recurring expense")
                .arg("--start")
                .arg(month0)
                .arg("--months")
                .arg("6")
                .arg("--project-months")
                .arg("6")
                .arg("--minimum-balance")
                .arg("8000")
                .arg("--raw");
        },
    );

    // Reports.
    capture(
        &mut outputs,
        "report_monthly_spend",
        &config_dir,
        &data_dir,
        |cmd| {
            cmd.arg("report")
                .arg("monthly-spend")
                .arg("--month")
                .arg("2026-03")
                .arg("--json");
        },
    );
    capture(
        &mut outputs,
        "report_cashflow",
        &config_dir,
        &data_dir,
        |cmd| {
            cmd.arg("report")
                .arg("cashflow")
                .arg("--month")
                .arg("2026-03")
                .arg("--json");
        },
    );
    capture(
        &mut outputs,
        "report_forecast_vs_actual",
        &config_dir,
        &data_dir,
        |cmd| {
            cmd.arg("report")
                .arg("forecast-vs-actual")
                .arg("--month")
                .arg("2026-03")
                .arg("--json");
        },
    );
    capture(
        &mut outputs,
        "report_card_summary",
        &config_dir,
        &data_dir,
        |cmd| {
            cmd.arg("report")
                .arg("card-summary")
                .arg("--month")
                .arg("2026-03")
                .arg("--json");
        },
    );
    capture(
        &mut outputs,
        "report_budget_status",
        &config_dir,
        &data_dir,
        |cmd| {
            cmd.arg("report")
                .arg("budget-status")
                .arg("--month")
                .arg("2026-03")
                .arg("--json");
        },
    );
    capture(
        &mut outputs,
        "report_uncategorized",
        &config_dir,
        &data_dir,
        |cmd| {
            cmd.arg("report")
                .arg("uncategorized")
                .arg("--limit")
                .arg("10");
        },
    );
    capture(
        &mut outputs,
        "report_scenario",
        &config_dir,
        &data_dir,
        |cmd| {
            cmd.arg("report")
                .arg("scenario")
                .arg("--month")
                .arg("2026-04")
                .arg("--history-months")
                .arg("1")
                .arg("--extra-expense")
                .arg("80")
                .arg("--json");
        },
    );

    // Plan scenarios.
    let created = capture(
        &mut outputs,
        "scenario_create",
        &config_dir,
        &data_dir,
        |cmd| {
            cmd.arg("scenario")
                .arg("create")
                .arg("--name")
                .arg("plano de teste")
                .arg("--raw");
        },
    );
    let scenario_id = serde_json::from_str::<Value>(&created)
        .expect("scenario create json")
        .get("scenario_id")
        .and_then(Value::as_str)
        .expect("scenario_id")
        .to_string();

    capture(
        &mut outputs,
        "scenario_add",
        &config_dir,
        &data_dir,
        |cmd| {
            cmd.arg("scenario")
                .arg("add")
                .arg(&scenario_id)
                .arg("--month")
                .arg(month2)
                .arg("--amount=-2000.00")
                .arg("--description")
                .arg("viagem")
                .arg("--raw");
        },
    );
    capture(
        &mut outputs,
        "scenario_adjust",
        &config_dir,
        &data_dir,
        |cmd| {
            cmd.arg("scenario")
                .arg("adjust")
                .arg(&scenario_id)
                .arg("--forecast")
                .arg("plano_mes1")
                .arg("--amount=-100.00")
                .arg("--raw");
        },
    );
    capture(
        &mut outputs,
        "scenario_skip",
        &config_dir,
        &data_dir,
        |cmd| {
            cmd.arg("scenario")
                .arg("skip")
                .arg(&scenario_id)
                .arg("--forecast")
                .arg("plano_mes2")
                .arg("--raw");
        },
    );
    capture(
        &mut outputs,
        "scenario_installment",
        &config_dir,
        &data_dir,
        |cmd| {
            cmd.arg("scenario")
                .arg("installment")
                .arg(&scenario_id)
                .arg("--start")
                .arg(month1)
                .arg("--amount=-300.00")
                .arg("--months")
                .arg("6")
                .arg("--description")
                .arg("sofa novo")
                .arg("--raw");
        },
    );
    capture(
        &mut outputs,
        "scenario_show_before",
        &config_dir,
        &data_dir,
        |cmd| {
            cmd.arg("scenario")
                .arg("show")
                .arg(&scenario_id)
                .arg("--raw");
        },
    );
    capture(
        &mut outputs,
        "scenario_diff",
        &config_dir,
        &data_dir,
        |cmd| {
            cmd.arg("scenario")
                .arg("diff")
                .arg(&scenario_id)
                .arg("--raw");
        },
    );
    capture(
        &mut outputs,
        "scenario_promote_dry",
        &config_dir,
        &data_dir,
        |cmd| {
            cmd.arg("scenario")
                .arg("promote")
                .arg(&scenario_id)
                .arg("--dry-run")
                .arg("--raw");
        },
    );
    capture(
        &mut outputs,
        "scenario_promote",
        &config_dir,
        &data_dir,
        |cmd| {
            cmd.arg("scenario")
                .arg("promote")
                .arg(&scenario_id)
                .arg("--raw");
        },
    );
    capture(
        &mut outputs,
        "scenario_promote_second",
        &config_dir,
        &data_dir,
        |cmd| {
            cmd.arg("scenario")
                .arg("promote")
                .arg(&scenario_id)
                .arg("--raw");
        },
    );
    capture(
        &mut outputs,
        "scenario_show_after",
        &config_dir,
        &data_dir,
        |cmd| {
            cmd.arg("scenario")
                .arg("show")
                .arg(&scenario_id)
                .arg("--raw");
        },
    );
    capture(
        &mut outputs,
        "scenario_list_all",
        &config_dir,
        &data_dir,
        |cmd| {
            cmd.arg("scenario").arg("list").arg("--all").arg("--raw");
        },
    );

    let created_second = capture(
        &mut outputs,
        "scenario_create_second",
        &config_dir,
        &data_dir,
        |cmd| {
            cmd.arg("scenario")
                .arg("create")
                .arg("--name")
                .arg("descartar teste")
                .arg("--raw");
        },
    );
    let second_id = serde_json::from_str::<Value>(&created_second)
        .expect("second scenario create json")
        .get("scenario_id")
        .and_then(Value::as_str)
        .expect("second scenario_id")
        .to_string();
    capture(
        &mut outputs,
        "scenario_add_second",
        &config_dir,
        &data_dir,
        |cmd| {
            cmd.arg("scenario")
                .arg("add")
                .arg(&second_id)
                .arg("--month")
                .arg(month2)
                .arg("--amount=-10.00")
                .arg("--description")
                .arg("teste")
                .arg("--raw");
        },
    );
    run_ok(&config_dir, &data_dir, |cmd| {
        cmd.arg("scenario").arg("archive").arg(&second_id);
    });
    capture(
        &mut outputs,
        "scenario_list_archived",
        &config_dir,
        &data_dir,
        |cmd| {
            cmd.arg("scenario").arg("list").arg("--all").arg("--raw");
        },
    );
    run_ok(&config_dir, &data_dir, |cmd| {
        cmd.arg("scenario").arg("delete").arg(&second_id);
    });
    capture(
        &mut outputs,
        "scenario_list_deleted",
        &config_dir,
        &data_dir,
        |cmd| {
            cmd.arg("scenario").arg("list").arg("--all").arg("--raw");
        },
    );

    outputs
}

#[test]
fn e2e_postgres_matches_sqlite_sequence() {
    let temp = TempDir::new().expect("tempdir");
    let cluster = PostgresCluster::start().expect("start throwaway Postgres cluster");

    let month0 = month_ref_from_today(0);
    let month1 = month_ref_from_today(1);
    let month2 = month_ref_from_today(2);

    let sqlite_outputs = run_backend(
        &temp.path().join("sqlite"),
        "local",
        None,
        &month0,
        &month1,
        &month2,
    );
    let postgres_outputs = run_backend(
        &temp.path().join("postgres"),
        "postgres",
        Some(cluster.url()),
        &month0,
        &month1,
        &month2,
    );

    assert_eq!(
        sqlite_outputs.keys().collect::<Vec<_>>(),
        postgres_outputs.keys().collect::<Vec<_>>(),
        "both backends must run the same command sequence"
    );
    for (label, sqlite) in &sqlite_outputs {
        let postgres = postgres_outputs
            .get(label)
            .unwrap_or_else(|| panic!("missing postgres output for {label}"));
        assert_eq!(
            sqlite, postgres,
            "postgres output differs from sqlite for {label}\n--- sqlite ---\n{sqlite}\n--- postgres ---\n{postgres}"
        );
    }
}
