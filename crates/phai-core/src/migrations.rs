use crate::config::AppConfig;
use crate::storage::FinanceStore;
use anyhow::{bail, Result};

type Migration = (&'static str, &'static str);

const POSTGRES_MIGRATIONS: [Migration; 46] = [
    (
        "001_initial",
        include_str!("../../../schema/postgres/001_initial.sql"),
    ),
    (
        "002_add_forecast",
        include_str!("../../../schema/postgres/002_add_forecast.sql"),
    ),
    (
        "003_create_views",
        include_str!("../../../schema/postgres/003_create_views.sql"),
    ),
    (
        "004_create_reporting_views",
        include_str!("../../../schema/postgres/004_create_reporting_views.sql"),
    ),
    (
        "005_refine_reporting_views",
        include_str!("../../../schema/postgres/005_refine_reporting_views.sql"),
    ),
    (
        "006_harden",
        include_str!("../../../schema/postgres/006_harden.sql"),
    ),
    (
        "007_fix_credit_card_sign",
        include_str!("../../../schema/postgres/007_fix_credit_card_sign.sql"),
    ),
    (
        "008_exclude_internal_from_reports",
        include_str!("../../../schema/postgres/008_exclude_internal_from_reports.sql"),
    ),
    (
        "009_fix_remaining_credit_card_sign",
        include_str!("../../../schema/postgres/009_fix_remaining_credit_card_sign.sql"),
    ),
    (
        "010_internal_categories_table",
        include_str!("../../../schema/postgres/010_internal_categories_table.sql"),
    ),
    (
        "011_reclassify_internal_transfers",
        include_str!("../../../schema/postgres/011_reclassify_internal_transfers.sql"),
    ),
    (
        "012_effective_transactions_view",
        include_str!("../../../schema/postgres/012_effective_transactions_view.sql"),
    ),
    (
        "013_display_labels_view",
        include_str!("../../../schema/postgres/013_display_labels_view.sql"),
    ),
    (
        "014_reportable_transactions_view",
        include_str!("../../../schema/postgres/014_reportable_transactions_view.sql"),
    ),
    (
        "015_update_reportable_legacy_filter",
        include_str!("../../../schema/postgres/015_update_reportable_legacy_filter.sql"),
    ),
    (
        "016_account_snapshots",
        include_str!("../../../schema/postgres/016_account_snapshots.sql"),
    ),
    (
        "017_category_budgets",
        include_str!("../../../schema/postgres/017_category_budgets.sql"),
    ),
    (
        "018_enrichment",
        include_str!("../../../schema/postgres/018_enrichment.sql"),
    ),
    (
        "019_card_billing_cycle",
        include_str!("../../../schema/postgres/019_card_billing_cycle.sql"),
    ),
    (
        "020_card_open_now_fix",
        include_str!("../../../schema/postgres/020_card_open_now_fix.sql"),
    ),
    (
        "021_normalize_payment_status",
        include_str!("../../../schema/postgres/021_normalize_payment_status.sql"),
    ),
    (
        "022_consolidate_slug_dashes",
        include_str!("../../../schema/postgres/022_consolidate_slug_dashes.sql"),
    ),
    (
        "023_revisar_fallback",
        include_str!("../../../schema/postgres/023_revisar_fallback.sql"),
    ),
    (
        "024_streaming_to_assinaturas",
        include_str!("../../../schema/postgres/024_streaming_to_assinaturas.sql"),
    ),
    (
        "025_cashback_as_expense_reduction",
        include_str!("../../../schema/postgres/025_cashback_as_expense_reduction.sql"),
    ),
    (
        "026_drop_phantom_account",
        include_str!("../../../schema/postgres/026_drop_phantom_account.sql"),
    ),
    (
        "027_amount_cents",
        include_str!("../../../schema/postgres/027_amount_cents.sql"),
    ),
    (
        "028_amount_cents_views",
        include_str!("../../../schema/postgres/028_amount_cents_views.sql"),
    ),
    (
        "029_dedup_cashflow_card_summary",
        include_str!("../../../schema/postgres/029_dedup_cashflow_card_summary.sql"),
    ),
    (
        "030_dedup_cashflow_card_summary",
        include_str!("../../../schema/postgres/030_dedup_cashflow_card_summary.sql"),
    ),
    (
        "031_amount_cents_views_fix",
        include_str!("../../../schema/postgres/031_amount_cents_views_fix.sql"),
    ),
    (
        "032_fix_reportable_dedup",
        include_str!("../../../schema/postgres/032_fix_reportable_dedup.sql"),
    ),
    (
        "033_transaction_anatomy",
        include_str!("../../../schema/postgres/033_transaction_anatomy.sql"),
    ),
    (
        "034_forecast_template",
        include_str!("../../../schema/postgres/034_forecast_template.sql"),
    ),
    (
        "035_fix_card_summary_double_count",
        include_str!("../../../schema/postgres/035_fix_card_summary_double_count.sql"),
    ),
    (
        "036_internal_same_person_transfer",
        include_str!("../../../schema/postgres/036_internal_same_person_transfer.sql"),
    ),
    (
        "037_cashflow_basis",
        include_str!("../../../schema/postgres/037_cashflow_basis.sql"),
    ),
    (
        "038_reportable_ofx_dedup",
        include_str!("../../../schema/postgres/038_reportable_ofx_dedup.sql"),
    ),
    (
        "039_card_summary_closing_boundary",
        include_str!("../../../schema/postgres/039_card_summary_closing_boundary.sql"),
    ),
    (
        "040_transaction_tier",
        include_str!("../../../schema/postgres/040_transaction_tier.sql"),
    ),
    (
        "041_plan_scenario",
        include_str!("../../../schema/postgres/041_plan_scenario.sql"),
    ),
    (
        "042_reportable_installment_posted_dedup",
        include_str!("../../../schema/postgres/042_reportable_installment_posted_dedup.sql"),
    ),
    (
        "043_reportable_ofx_day_shift",
        include_str!("../../../schema/postgres/043_reportable_ofx_day_shift.sql"),
    ),
    (
        "044_transaction_splits",
        include_str!("../../../schema/postgres/044_transaction_splits.sql"),
    ),
    (
        "045_receipt_items",
        include_str!("../../../schema/postgres/045_receipt_items.sql"),
    ),
    (
        "046_member_role",
        include_str!("../../../schema/postgres/046_member_role.sql"),
    ),
];

pub async fn run_migrations(store: &dyn FinanceStore, _config: &AppConfig) -> Result<Vec<String>> {
    let applied = store.applied_migrations().await?;
    let mut executed = Vec::new();

    for (version, sql) in &POSTGRES_MIGRATIONS {
        if applied.contains(*version) {
            continue;
        }
        eprintln!(
            "[migration] applying {version} ({len} bytes)",
            len = sql.len()
        );
        if let Err(ref e) = store.apply_sql(sql).await {
            eprintln!("[migration] FAILED {version}: {e}\n--- SQL ---\n{sql}\n--- END SQL ---",);
            bail!("{e}");
        }
        store.record_migration(version).await?;
        executed.push((*version).to_string());
    }

    Ok(executed)
}

#[cfg(test)]
mod tests {
    use super::POSTGRES_MIGRATIONS;

    #[test]
    fn internal_same_person_transfer_migration_is_registered() {
        assert!(POSTGRES_MIGRATIONS
            .iter()
            .any(|(version, _)| *version == "036_internal_same_person_transfer"));
    }

    #[test]
    fn postgres_migrations_include_split_and_receipt_tables() {
        assert!(POSTGRES_MIGRATIONS
            .iter()
            .any(|(version, _)| *version == "044_transaction_splits"));
        assert!(POSTGRES_MIGRATIONS
            .iter()
            .any(|(version, _)| *version == "045_receipt_items"));
        assert!(POSTGRES_MIGRATIONS
            .iter()
            .any(|(version, _)| *version == "046_member_role"));
    }

    #[test]
    fn plan_scenario_migration_is_registered() {
        assert!(POSTGRES_MIGRATIONS
            .iter()
            .any(|(version, _)| *version == "041_plan_scenario"));
    }
}
