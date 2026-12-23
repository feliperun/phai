//! What a month still expects to receive and pay, on the cash basis of
//! [ADR-0025](../../../docs/adr/0025-cashflow-basis-bill-explosion.md).
//!
//! Forecasts settle in three different ways, and the projection has to treat
//! each one on its own terms:
//!
//! * a **budget** ("Alimentação", no account, parent category) is consumed by
//!   the month's spend, so only the unspent part is still expected;
//! * a dated **item** (salary, installment, a weekly service) is expected in
//!   full until it happens, in the month its cash moves: a card purchase leaves
//!   the account when the bill is paid, not on its own date;
//! * a **card bill** is already in the bars as its individual purchases, but
//!   until it is paid the checking balance has not felt it.
//!
//! Pure data transforms: [`crate::cashflow_chart`] does the fetching.

use std::collections::HashMap;

use chrono::{Duration, NaiveDate};
use phai_core::cashflow::BillingCycles;
use phai_core::models::{ForecastRecord, TransactionRecord};
use rust_decimal::Decimal;

use crate::forecast_cmd::amount_matches;

/// How many days before its due date an item may already have happened. Same
/// tolerance reconciliation uses, which only looks at due dates up to today.
const EARLY_ITEM_DAYS: i64 = 3;
/// A bill is often paid between closing and due date, further ahead than an item.
pub(crate) const EARLY_BILL_DAYS: i64 = 10;

const CARD_PAYMENT_CATEGORY: &str = "credit-card-payment";

/// Amounts a month still expects. All fields are positive magnitudes.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct StillExpected {
    pub inflows: Decimal,
    pub outflows: Decimal,
    /// Card bills due in the month and not paid yet. Their purchases are already
    /// counted as spend, so this moves the balance and never the bars.
    pub unpaid_bills: Decimal,
}

impl StillExpected {
    /// Card purchases already made that a future month's bill will charge, as
    /// the month's realized `net` (negative when money leaves).
    pub(crate) fn absorb_committed_purchases(&mut self, net: Decimal) {
        if net < Decimal::ZERO {
            self.outflows += net.abs();
        } else {
            self.inflows += net;
        }
        // The bill is those same purchases.
        self.unpaid_bills = Decimal::ZERO;
    }

    /// How far the checking balance still moves in the month.
    pub(crate) fn balance_change(&self) -> Decimal {
        self.inflows - self.outflows - self.unpaid_bills
    }
}

/// Sum what `upcoming` still brings to `month_ref` (`YYYY-MM`).
/// `realized_by_category` is the month's spend per parent category.
pub(crate) fn still_expected(
    month_ref: &str,
    upcoming: &[ForecastRecord],
    cycles: &BillingCycles,
    realized_by_category: &HashMap<String, Decimal>,
) -> StillExpected {
    let mut expected = StillExpected::default();
    let mut budgets: HashMap<String, Decimal> = HashMap::new();
    for forecast in upcoming {
        if cash_month(forecast, cycles).as_deref() != Some(month_ref) {
            continue;
        }
        let magnitude = forecast.amount.abs();
        if is_card_bill(forecast) {
            expected.unpaid_bills += magnitude;
        } else if forecast.amount > Decimal::ZERO {
            expected.inflows += magnitude;
        } else if is_budget(forecast) {
            *budgets
                .entry(parent_category(forecast.category_id.as_deref()))
                .or_default() += magnitude;
        } else {
            expected.outflows += magnitude;
        }
    }
    expected.outflows += unspent_budget(&budgets, realized_by_category);
    expected
}

/// Forecasts from `upcoming` that have not happened yet, judging by `recent`
/// transactions: a salary that landed two days early is money in the account,
/// not money still to come.
pub(crate) fn not_yet_settled(
    upcoming: Vec<ForecastRecord>,
    recent: &[TransactionRecord],
) -> Vec<ForecastRecord> {
    upcoming
        .into_iter()
        .filter(|forecast| !recent.iter().any(|tx| settles(tx, forecast)))
        .collect()
}

fn settles(tx: &TransactionRecord, forecast: &ForecastRecord) -> bool {
    let Some(due) = forecast.due_date else {
        return false;
    };
    if !amount_matches(forecast.amount, tx.amount) {
        return false;
    }
    if is_card_bill(forecast) {
        return tx.category_id.as_deref() == Some(CARD_PAYMENT_CATEGORY)
            && is_shortly_before(tx.transaction_date, due, EARLY_BILL_DAYS);
    }
    forecast.account_id.is_some()
        && forecast.account_id == tx.account_id
        && is_shortly_before(tx.transaction_date, due, EARLY_ITEM_DAYS)
}

fn is_shortly_before(date: NaiveDate, due: NaiveDate, days: i64) -> bool {
    date <= due && due - date <= Duration::days(days)
}

/// Month in which the forecast moves the checking account.
fn cash_month(forecast: &ForecastRecord, cycles: &BillingCycles) -> Option<String> {
    let due = forecast.due_date?;
    if is_card_bill(forecast) {
        // The bill's own due date is the payment, not a purchase on the card.
        return Some(cycles.cash_month(None, due));
    }
    Some(cycles.cash_month(forecast.account_id.as_deref(), due))
}

fn is_card_bill(forecast: &ForecastRecord) -> bool {
    forecast.recurrence.as_deref() == Some("card-cycle")
        || forecast
            .metadata_json
            .get("source")
            .and_then(|v| v.as_str())
            == Some("card-open-bill")
}

/// A category-wide amount for the month, with no account to settle against. A
/// subcategory without an account ("IPTU, cota única") is one dated expense.
fn is_budget(forecast: &ForecastRecord) -> bool {
    forecast.account_id.is_none()
        && forecast
            .category_id
            .as_deref()
            .is_some_and(|c| !c.is_empty() && !c.contains(':'))
}

/// Roll a (sub)category id up to its parent: `"moradia:servicos"` → `"moradia"`.
/// Empty/`None` maps to the `"sem-categoria"` bucket `v_monthly_spend` uses.
pub(crate) fn parent_category(category_id: Option<&str>) -> String {
    match category_id {
        None | Some("") => "sem-categoria".to_string(),
        Some(c) => c.split(':').next().unwrap_or(c).to_string(),
    }
}

/// Part of each budget not spent yet. An overspent category contributes zero:
/// its spend is already in the realized bar.
fn unspent_budget(
    budgets: &HashMap<String, Decimal>,
    realized_by_category: &HashMap<String, Decimal>,
) -> Decimal {
    budgets
        .iter()
        .map(|(category, budget)| {
            let realized = realized_by_category
                .get(category)
                .copied()
                .unwrap_or(Decimal::ZERO);
            (*budget - realized).max(Decimal::ZERO)
        })
        .sum()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use chrono::Utc;
    use phai_core::models::AccountRecord;
    use rust_decimal_macros::dec;
    use serde_json::json;

    pub(crate) fn forecast(
        due: NaiveDate,
        amount: Decimal,
        category: Option<&str>,
    ) -> ForecastRecord {
        let id = format!("{due}:{amount}:{}", category.unwrap_or("-"));
        ForecastRecord {
            forecast_id: id.clone(),
            due_date: Some(due),
            description: "previsão".into(),
            amount,
            category_id: category.map(str::to_string),
            account_id: None,
            status: "ativo".into(),
            recurrence: None,
            actor_id: "test".into(),
            idempotency_key: id,
            metadata_json: json!({}),
            created_at: Utc::now(),
            updated_at: Utc::now(),
            template_id: None,
            realized_transaction_id: None,
            realized_at: None,
        }
    }

    fn on(account: &str, mut f: ForecastRecord) -> ForecastRecord {
        f.account_id = Some(account.into());
        f
    }

    fn bill(due: NaiveDate, amount: Decimal) -> ForecastRecord {
        let mut f = on("cartao", forecast(due, amount, None));
        f.recurrence = Some("card-cycle".into());
        f
    }

    fn paid(date: NaiveDate, account: &str, amount: Decimal, category: &str) -> TransactionRecord {
        serde_json::from_value(json!({
            "transaction_id": "tx", "account_id": account, "transaction_date": date,
            "raw_description": "tx", "amount": amount, "tx_type": "debit",
            "category_id": category, "category_source": "manual", "payment_status": "paid",
            "source": "pluggy", "actor_id": "test", "idempotency_key": "tx",
            "metadata_json": {}, "created_at": Utc::now(), "updated_at": Utc::now(),
        }))
        .unwrap()
    }

    fn may(day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 5, day).unwrap()
    }

    /// One checking account and one card that closes on day 10, due on day 17.
    fn cycles() -> BillingCycles {
        let account = |id: &str, kind: &str, meta| AccountRecord {
            account_id: id.into(),
            owner: "ana".into(),
            account_type: kind.into(),
            bank: "banco".into(),
            label: id.into(),
            pluggy_account_id: None,
            pluggy_item_id: None,
            status: "active".into(),
            actor_id: "test".into(),
            idempotency_key: id.into(),
            metadata_json: meta,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        BillingCycles::from_accounts(&[
            account("conta", "checking", json!({})),
            account(
                "cartao",
                "credit",
                json!({"billing_closing_day": "10", "billing_due_day": "17"}),
            ),
        ])
    }

    fn spent(category: &str, amount: Decimal) -> HashMap<String, Decimal> {
        HashMap::from([(category.to_string(), amount)])
    }

    fn may_expects(upcoming: &[ForecastRecord], spent: &HashMap<String, Decimal>) -> StillExpected {
        still_expected("2026-05", upcoming, &cycles(), spent)
    }

    #[test]
    fn a_late_salary_is_expected_in_full_whatever_already_came_in() {
        let salary = on("conta", forecast(may(30), dec!(3000), Some("receitas")));
        assert_eq!(may_expects(&[salary], &HashMap::new()).inflows, dec!(3000));
    }

    #[test]
    fn a_dated_item_is_not_consumed_by_the_category_spend() {
        let service = on(
            "conta",
            forecast(may(30), dec!(-150), Some("moradia:servicos")),
        );
        assert_eq!(
            may_expects(&[service], &spent("moradia", dec!(5000))).outflows,
            dec!(150)
        );
    }

    #[test]
    fn a_subcategory_without_account_is_one_dated_expense() {
        let tax = forecast(may(28), dec!(-900), Some("moradia:impostos"));
        assert_eq!(
            may_expects(&[tax], &spent("moradia", dec!(5000))).outflows,
            dec!(900)
        );
    }

    #[test]
    fn a_budget_expects_only_what_was_not_spent() {
        let budget = forecast(may(31), dec!(-1000), Some("mercado"));
        let expects = |already| {
            may_expects(std::slice::from_ref(&budget), &spent("mercado", already)).outflows
        };
        assert_eq!(expects(dec!(300)), dec!(700));
        assert_eq!(expects(dec!(1200)), dec!(0));
        assert_eq!(expects(dec!(0)), dec!(1000));
    }

    #[test]
    fn a_card_purchase_is_expected_when_its_bill_is_paid() {
        let before_closing = on("cartao", forecast(may(9), dec!(-80), None));
        let after_closing = on("cartao", forecast(may(25), dec!(-100), None));
        let upcoming = [before_closing, after_closing];
        assert_eq!(may_expects(&upcoming, &HashMap::new()).outflows, dec!(80));
        let june = still_expected("2026-06", &upcoming, &cycles(), &HashMap::new());
        assert_eq!(june.outflows, dec!(100));
    }

    #[test]
    fn an_unpaid_bill_moves_the_balance_and_not_the_bars() {
        let expected = may_expects(&[bill(may(17), dec!(-2000))], &HashMap::new());
        assert_eq!(expected.outflows, dec!(0));
        assert_eq!(expected.balance_change(), dec!(-2000));
    }

    #[test]
    fn purchases_already_made_replace_the_future_bill() {
        let mut expected = may_expects(&[bill(may(17), dec!(-2000))], &HashMap::new());
        expected.absorb_committed_purchases(dec!(-1900));
        assert_eq!(expected.outflows, dec!(1900));
        assert_eq!(expected.balance_change(), dec!(-1900));
    }

    #[test]
    fn what_happened_early_is_no_longer_expected() {
        let salary = on("conta", forecast(may(20), dec!(3000), Some("receitas")));
        let card_bill = bill(may(17), dec!(-2000));
        let recent = [
            paid(may(18), "conta", dec!(3000), "receitas"),
            paid(may(12), "conta", dec!(-2000), "credit-card-payment"),
        ];
        assert!(not_yet_settled(vec![salary, card_bill], &recent).is_empty());
    }

    #[test]
    fn an_unrelated_payment_leaves_the_forecast_expected() {
        let service = on(
            "conta",
            forecast(may(20), dec!(-150), Some("moradia:servicos")),
        );
        let card_bill = bill(may(17), dec!(-2000));
        let recent = [
            // Last week's visit, the same amount on another account, and a
            // purchase that happens to cost as much as the bill.
            paid(may(13), "conta", dec!(-150), "moradia:servicos"),
            paid(may(19), "outra", dec!(-150), "moradia:servicos"),
            paid(may(12), "conta", dec!(-2000), "compras"),
        ];
        assert_eq!(not_yet_settled(vec![service, card_bill], &recent).len(), 2);
    }
}
