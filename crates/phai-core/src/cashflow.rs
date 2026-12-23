//! Canonical cash-flow bucketing — the single Rust source of truth for which
//! month a transaction's cash actually moves in (`cash_month`).
//!
//! This mirrors the SQL view `v_transactions_cashbasis` (migration 037) exactly
//! so Rust-side surfaces (the web bridge, reports) agree with the database. See
//! [ADR-0025](../../docs/adr/0025-cashflow-basis-bill-explosion.md):
//!
//! * non-card accounts → the transaction's own month (cash moves immediately);
//! * credit cards → the month the bill containing the purchase is due/paid,
//!   from `billing_closing_day` (which cycle it closes in: day ≤ closing stays
//!   in the current cycle) plus `billing_due_day` (a one-month roll when the due
//!   day precedes the closing day).

use std::collections::HashMap;

use chrono::{Datelike, NaiveDate};
use serde_json::Value;

use crate::models::AccountRecord;

/// Billing cycle of every known account, to bucket dated amounts by the month
/// their cash moves in.
#[derive(Debug, Clone, Default)]
pub struct BillingCycles {
    by_account: HashMap<String, BillingCycle>,
}

#[derive(Debug, Clone, Copy)]
struct BillingCycle {
    is_credit: bool,
    closing_day: Option<u32>,
    due_day: Option<u32>,
}

impl BillingCycles {
    pub fn from_accounts(accounts: &[AccountRecord]) -> Self {
        let by_account = accounts
            .iter()
            .map(|a| {
                let cycle = BillingCycle {
                    is_credit: a.account_type == "credit",
                    closing_day: billing_day(&a.metadata_json, "billing_closing_day"),
                    due_day: billing_day(&a.metadata_json, "billing_due_day"),
                };
                (a.account_id.clone(), cycle)
            })
            .collect();
        Self { by_account }
    }

    pub fn is_credit_card(&self, account_id: &str) -> bool {
        self.by_account.get(account_id).is_some_and(|c| c.is_credit)
    }

    /// Cash month (`"%Y-%m"`) of an amount dated `date` on `account_id`. Without
    /// a known account it is the month of the date itself.
    pub fn cash_month(&self, account_id: Option<&str>, date: NaiveDate) -> String {
        match account_id.and_then(|id| self.by_account.get(id)) {
            Some(c) => cash_month_for(date, c.is_credit, c.closing_day, c.due_day),
            None => cash_month_for(date, false, None, None),
        }
    }
}

/// Parse a `billing_closing_day` / `billing_due_day` value (stored as a string
/// or a number) from account metadata.
pub fn billing_day(metadata: &Value, key: &str) -> Option<u32> {
    match metadata.get(key)? {
        Value::String(s) => s.trim().parse::<u32>().ok(),
        Value::Number(n) => n.as_u64().map(|d| d as u32),
        _ => None,
    }
    .filter(|d| (1..=31).contains(d))
}

/// Compute the canonical `cash_month` (`"%Y-%m"`) for a transaction.
///
/// `is_credit` is the account's `account_type == "credit"`. `closing_day` and
/// `due_day` come from the account's `billing_closing_day` / `billing_due_day`
/// metadata. A card without a closing day falls back to the posting month, as
/// do all non-card accounts.
pub fn cash_month_for(
    date: NaiveDate,
    is_credit: bool,
    closing_day: Option<u32>,
    due_day: Option<u32>,
) -> String {
    let Some(closing) = closing_day.filter(|day| is_credit && (1..=31).contains(day)) else {
        return format!("{:04}-{:02}", date.year(), date.month());
    };
    // A charge on or after the closing day belongs to the cycle that closes
    // next month — Brazilian statements treat the closing day as the first day
    // of the new cycle (Nubank's OFX DTSTART = closing day is inclusive). A due
    // day that precedes the closing day rolls payment one more month.
    let mut offset: i32 = if date.day() >= closing { 1 } else { 0 };
    if let Some(due) = due_day.filter(|day| (1..=31).contains(day)) {
        if due < closing {
            offset += 1;
        }
    }
    let zero_based = date.year() * 12 + date.month0() as i32 + offset;
    let year = zero_based.div_euclid(12);
    let month = zero_based.rem_euclid(12) as u32 + 1;
    format!("{year:04}-{month:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    #[test]
    fn non_card_keeps_posting_month() {
        assert_eq!(
            cash_month_for(d(2026, 5, 10), false, Some(3), Some(10)),
            "2026-05"
        );
        assert_eq!(cash_month_for(d(2026, 5, 10), false, None, None), "2026-05");
    }

    #[test]
    fn card_without_closing_day_keeps_posting_month() {
        assert_eq!(cash_month_for(d(2026, 5, 10), true, None, None), "2026-05");
    }

    #[test]
    fn card_purchase_after_closing_rolls_to_due_month() {
        // closing 3, due 10: a 2026-04-28 swipe closes in the May cycle, due May.
        assert_eq!(
            cash_month_for(d(2026, 4, 28), true, Some(3), Some(10)),
            "2026-05"
        );
    }

    #[test]
    fn card_purchase_before_closing_stays_in_cycle() {
        // closing 10, due 17: a 2026-04-05 swipe (< 10) closes/pays in April.
        assert_eq!(
            cash_month_for(d(2026, 4, 5), true, Some(10), Some(17)),
            "2026-04"
        );
    }

    #[test]
    fn card_purchase_on_closing_day_rolls_to_next_cycle() {
        // Felipe's real card: closing 10, due 18. A 2026-04-10 swipe (== closing)
        // is the first day of the cycle that closes 2026-05-10 and is paid in
        // May — it must land in 2026-05, not April. See the OFX DTSTART boundary.
        assert_eq!(
            cash_month_for(d(2026, 4, 10), true, Some(10), Some(18)),
            "2026-05"
        );
    }

    #[test]
    fn due_before_closing_rolls_extra_month() {
        // closing 25, due 5: a 2026-04-10 swipe closes April, due 2026-05-05.
        assert_eq!(
            cash_month_for(d(2026, 4, 10), true, Some(25), Some(5)),
            "2026-05"
        );
    }

    #[test]
    fn year_boundary_rolls_correctly() {
        // closing 3, due 10: a 2026-12-28 swipe closes in the Jan-2027 cycle.
        assert_eq!(
            cash_month_for(d(2026, 12, 28), true, Some(3), Some(10)),
            "2027-01"
        );
    }

    #[test]
    fn invalid_billing_days_do_not_shift_cash_month() {
        assert_eq!(
            cash_month_for(d(2026, 4, 10), true, Some(0), Some(10)),
            "2026-04"
        );
        assert_eq!(
            cash_month_for(d(2026, 4, 10), true, Some(32), Some(10)),
            "2026-04"
        );
        assert_eq!(
            cash_month_for(d(2026, 4, 10), true, Some(25), Some(0)),
            "2026-04"
        );
    }
}
