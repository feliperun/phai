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
    assert!(!stdout.trim().is_empty(), "{label} printed no output");
    outputs.insert(label.to_string(), stdout.clone());
    stdout
}

fn output<'a>(outputs: &'a BTreeMap<String, String>, label: &str) -> &'a str {
    outputs
        .get(label)
        .unwrap_or_else(|| panic!("missing output for {label}"))
}

fn assert_contains(outputs: &BTreeMap<String, String>, label: &str, needle: &str) {
    let text = output(outputs, label);
    assert!(
        text.contains(needle),
        "{label} should contain {needle:?}, got:\n{text}"
    );
}

fn assert_not_contains(outputs: &BTreeMap<String, String>, label: &str, needle: &str) {
    let text = output(outputs, label);
    assert!(
        !text.contains(needle),
        "{label} should not contain {needle:?}, got:\n{text}"
    );
}

fn decimal_token(amount: &str) -> String {
    amount
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_string()
}

fn assert_amount(outputs: &BTreeMap<String, String>, label: &str, amount: &str) {
    let token = decimal_token(amount);
    assert_contains(outputs, label, &token);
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
                .arg("--amount=-350.00")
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
                .arg("--amount=-400.00")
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
fn e2e_postgres_sequence_prints_created_values() {
    let temp = TempDir::new().expect("tempdir");
    let cluster = PostgresCluster::start().expect("start throwaway Postgres cluster");

    let month0 = month_ref_from_today(0);
    let month1 = month_ref_from_today(1);
    let month2 = month_ref_from_today(2);

    let outputs = run_backend(
        &temp.path().join("postgres"),
        "postgres",
        Some(cluster.url()),
        &month0,
        &month1,
        &month2,
    );

    assert_contains(&outputs, "tx_list_context", "manual-checking-001");
    assert_contains(&outputs, "tx_list_context", "Exame de rotina anual");
    assert_contains(&outputs, "tx_find_manual", "Exame Laboratorio");
    assert_amount(&outputs, "tx_find_manual", "-120.00");
    assert_contains(
        &outputs,
        "tx_find_fixture_human",
        "Compra mensal de mercado",
    );

    assert_contains(&outputs, "rule_list_active", "farmacia_rule");
    assert_not_contains(&outputs, "rule_list_active", "disabled_rule");
    assert_contains(&outputs, "rule_list_all", "farmacia_rule");
    assert_contains(&outputs, "rule_list_all", "disabled_rule");
    assert_contains(&outputs, "rule_inspect", "farmacia_rule");
    assert_contains(&outputs, "rule_inspect", "saude:farmacia");

    assert_contains(&outputs, "budget_list", "alimentacao:mercado");
    assert_contains(&outputs, "budget_list", "saude:exames");
    assert_contains(&outputs, "budget_list", "transporte");
    assert_contains(&outputs, "budget_list_month", "alimentacao:mercado");
    assert_amount(&outputs, "budget_list_month", "650.00");
    assert_not_contains(&outputs, "budget_list_month", "saude:exames");

    assert_contains(
        &outputs,
        "forecast_scenario",
        "hypothetical recurring expense",
    );
    assert_amount(&outputs, "forecast_scenario", "-500.00");

    assert_contains(&outputs, "report_monthly_spend", "2026-03");
    assert_contains(&outputs, "report_card_summary", "2026-03");
    assert_contains(&outputs, "report_budget_status", "alimentacao:mercado");

    assert_contains(&outputs, "scenario_create", "plano de teste");
    assert_contains(&outputs, "scenario_add", "viagem");
    assert_amount(&outputs, "scenario_add", "-2000.00");
    assert_contains(&outputs, "scenario_adjust", "plano_mes1");
    assert_amount(&outputs, "scenario_adjust", "-100.00");
    assert_contains(&outputs, "scenario_skip", "plano_mes2");
    assert_contains(&outputs, "scenario_installment", "sofa novo");
    assert_amount(&outputs, "scenario_installment", "-300.00");
    assert_contains(&outputs, "scenario_show_before", "viagem");
    assert_contains(&outputs, "scenario_show_before", "sofa novo");
    assert_contains(&outputs, "scenario_show_after", "plano de teste");
    assert_contains(&outputs, "scenario_list_all", "plano de teste");
    assert_contains(&outputs, "scenario_create_second", "descartar teste");
    assert_contains(&outputs, "scenario_add_second", "teste");
    assert_amount(&outputs, "scenario_add_second", "-10.00");
    assert_contains(&outputs, "scenario_list_archived", "plano de teste");
    assert_contains(&outputs, "scenario_list_archived", "descartar teste");
    assert_contains(&outputs, "scenario_list_deleted", "plano de teste");
    assert_not_contains(&outputs, "scenario_list_deleted", "descartar teste");
}
