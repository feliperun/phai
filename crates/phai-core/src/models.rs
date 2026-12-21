use anyhow::{anyhow, Context, Result};
use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::str::FromStr;
use uuid::Uuid;

pub fn parse_datetime_or_now(value: Option<&str>) -> DateTime<Utc> {
    value
        .and_then(|raw| {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                None
            } else {
                DateTime::parse_from_rfc3339(trimmed).ok()
            }
        })
        .map(|value| value.with_timezone(&Utc))
        .unwrap_or_else(Utc::now)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeMetadata {
    pub actor_id: String,
    pub now: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountRecord {
    pub account_id: String,
    pub owner: String,
    pub account_type: String,
    pub bank: String,
    pub label: String,
    pub pluggy_account_id: Option<String>,
    pub pluggy_item_id: Option<String>,
    pub status: String,
    pub actor_id: String,
    pub idempotency_key: String,
    pub metadata_json: Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Whether an `account_type` is a cash/checking account (vs a credit card).
/// Pluggy types checking/savings accounts as `bank`; legacy/local data may use
/// `checking`. Both count toward the cash balance and pulse. Keep in sync with
/// the SQL `account_type IN ('checking', 'bank')` filters in `storage`.
pub fn is_checking_account_type(account_type: &str) -> bool {
    matches!(account_type, "checking" | "bank")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransactionRecord {
    pub transaction_id: String,
    pub account_id: Option<String>,
    pub transaction_date: NaiveDate,
    pub raw_description: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub merchant_name: Option<String>,
    #[serde(default)]
    pub purpose: Option<String>,
    pub amount: Decimal,
    /// Exact integer cents (`amount * 100`), derived automatically by the
    /// Postgres generated column. Read paths leave this `None` — callers that
    /// need cents should query the SQL view directly via `amount_cents` rather
    /// than going through this field. See ADR-0012.
    #[serde(default)]
    pub amount_cents: Option<i64>,
    pub tx_type: String,
    pub category_id: Option<String>,
    pub category_source: String,
    #[serde(default)]
    pub context: Option<String>,
    #[serde(default)]
    pub classifier_trace: Option<String>,
    pub payment_status: String,
    pub source: String,
    pub actor_id: String,
    pub idempotency_key: String,
    pub metadata_json: Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    #[serde(default)]
    pub enrichment_attempted_at: Option<DateTime<Utc>>,
}

impl TransactionRecord {
    pub fn display_description(&self) -> &str {
        self.description
            .as_deref()
            .filter(|value| !value.trim().is_empty())
            .or_else(|| {
                self.merchant_name
                    .as_deref()
                    .filter(|value| !value.trim().is_empty())
            })
            .unwrap_or(&self.raw_description)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TransactionSplitPayload {
    pub lines: Vec<TransactionSplitLinePayload>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TransactionSplitLinePayload {
    #[serde(default, rename = "lineId", alias = "line_id")]
    pub line_id: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(
        rename = "amount",
        alias = "lineAmount",
        alias = "line_amount",
        alias = "total",
        alias = "totalAmount",
        alias = "total_amount",
        deserialize_with = "crate::split_payload::deserialize_decimal_from_json"
    )]
    pub amount: Decimal,
    #[serde(default)]
    pub items: Vec<TransactionSplitItemPayload>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TransactionSplitItemPayload {
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default, rename = "itemCode", alias = "item_code")]
    pub item_code: Option<String>,
    #[serde(
        default,
        rename = "quantity",
        alias = "qty",
        deserialize_with = "crate::split_payload::deserialize_optional_decimal_from_json"
    )]
    pub quantity: Option<Decimal>,
    #[serde(
        default,
        rename = "unitPrice",
        alias = "unit_price",
        deserialize_with = "crate::split_payload::deserialize_optional_decimal_from_json"
    )]
    pub unit_price: Option<Decimal>,
    #[serde(
        default,
        rename = "amount",
        alias = "lineAmount",
        alias = "line_amount",
        alias = "total",
        alias = "totalAmount",
        alias = "total_amount",
        deserialize_with = "crate::split_payload::deserialize_optional_decimal_from_json"
    )]
    pub amount: Option<Decimal>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TransactionSplitLineRecord {
    pub split_id: String,
    pub transaction_id: String,
    pub line_index: i64,
    pub line_id: Option<String>,
    pub description: Option<String>,
    pub amount: Decimal,
    pub actor_id: String,
    pub idempotency_key: String,
    pub metadata_json: Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TransactionSplitItemRecord {
    pub split_item_id: String,
    pub split_id: String,
    pub transaction_id: String,
    pub line_index: i64,
    pub item_index: i64,
    pub description: Option<String>,
    pub item_code: Option<String>,
    pub quantity: Option<Decimal>,
    pub unit_price: Option<Decimal>,
    pub amount: Option<Decimal>,
    pub actor_id: String,
    pub idempotency_key: String,
    pub metadata_json: Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuleRecord {
    pub rule_id: String,
    pub body: String,
    pub status: String,
    pub actor_id: String,
    pub idempotency_key: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ForecastRecord {
    pub forecast_id: String,
    pub due_date: Option<NaiveDate>,
    pub description: String,
    pub amount: Decimal,
    pub category_id: Option<String>,
    pub account_id: Option<String>,
    pub status: String,
    pub recurrence: Option<String>,
    pub actor_id: String,
    pub idempotency_key: String,
    pub metadata_json: Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// FK to `forecast_template.template_id` when the row was materialised by
    /// the automation pipeline (ADR-0016). `None` for manual one-shot
    /// forecasts.
    #[serde(default)]
    pub template_id: Option<String>,
    /// Set by the reconciler when a transaction satisfies this forecast.
    #[serde(default)]
    pub realized_transaction_id: Option<String>,
    #[serde(default)]
    pub realized_at: Option<DateTime<Utc>>,
}

/// Template that drives forecast instances. See ADR-0016.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ForecastTemplateRecord {
    pub template_id: String,
    /// `installment` | `subscription` | `fixed` | `envelope`.
    pub kind: String,
    pub description: String,
    /// Normalised merchant key (e.g. lower-cased + collapsed whitespace).
    /// `None` for envelope templates (category-only).
    pub merchant_pattern: Option<String>,
    pub category_id: Option<String>,
    pub account_id: Option<String>,
    /// Signed magnitude — positive = inflow, negative = outflow (ADR-0016).
    pub amount: Decimal,
    pub amount_lower: Option<Decimal>,
    pub amount_upper: Option<Decimal>,
    /// `monthly` | `weekly` | `one-shot` | `card-cycle`.
    pub cadence: String,
    pub next_due_day: Option<i32>,
    pub start_date: NaiveDate,
    pub end_date: Option<NaiveDate>,
    /// Number of materialisations remaining for finite chains (installments).
    /// `None` for open-ended templates.
    pub remaining_count: Option<i32>,
    /// `detected` (machine) or `manual` (human-confirmed).
    pub source: String,
    pub confidence: Option<f64>,
    /// `ativo` | `pausado` | `descartado`.
    pub status: String,
    pub metadata_json: Value,
    pub actor_id: String,
    pub idempotency_key: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Named what-if planning scenario (ADR-0037). A scenario is a set of typed
/// deltas (`PlanChangeRecord`) layered over the live forecast baseline at
/// read time — nothing is copied, so the projection never goes stale.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlanScenarioRecord {
    pub scenario_id: String,
    pub name: String,
    pub description: Option<String>,
    /// `ativo` | `arquivado` | `promovido`.
    pub status: String,
    pub promoted_at: Option<DateTime<Utc>>,
    pub metadata_json: Value,
    pub actor_id: String,
    pub idempotency_key: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Typed delta inside a planning scenario (ADR-0037). Which optional fields
/// apply depends on [`PlanChangeKind`]; the rest stay `None`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlanChangeRecord {
    pub change_id: String,
    pub scenario_id: String,
    /// See [`PlanChangeKind`].
    pub kind: String,
    /// Target for `adjust_amount` / `skip_forecast`.
    pub target_forecast_id: Option<String>,
    /// Target for `end_template`.
    pub target_template_id: Option<String>,
    /// `YYYY-MM` — month of an `add_one_shot` entry.
    pub month: Option<String>,
    /// `YYYY-MM` — first affected month for `end_template` (inclusive) and
    /// `hypothetical_installment` (first parcel).
    pub effective_from: Option<String>,
    /// Signed magnitude — positive = inflow, negative = outflow. For
    /// `adjust_amount` this is the new absolute value, not a delta.
    pub amount: Option<Decimal>,
    /// Number of parcels for `hypothetical_installment`.
    pub months_count: Option<i32>,
    pub description: Option<String>,
    pub category_id: Option<String>,
    pub account_id: Option<String>,
    /// `ativo` | `orfao` | `aplicado`.
    pub status: String,
    pub payload_json: Value,
    pub actor_id: String,
    pub idempotency_key: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// The five delta operations a scenario supports (ADR-0037).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlanChangeKind {
    /// One-shot entry in a given month.
    AddOneShot,
    /// Override the amount of an existing forecast instance.
    AdjustAmount,
    /// Drop an existing forecast instance from the projection.
    SkipForecast,
    /// Stop a template from generating forecasts from a month onwards.
    EndTemplate,
    /// A hypothetical installment chain (N monthly parcels).
    HypotheticalInstallment,
}

impl PlanChangeKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            PlanChangeKind::AddOneShot => "add_one_shot",
            PlanChangeKind::AdjustAmount => "adjust_amount",
            PlanChangeKind::SkipForecast => "skip_forecast",
            PlanChangeKind::EndTemplate => "end_template",
            PlanChangeKind::HypotheticalInstallment => "hypothetical_installment",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "add_one_shot" => Some(PlanChangeKind::AddOneShot),
            "adjust_amount" => Some(PlanChangeKind::AdjustAmount),
            "skip_forecast" => Some(PlanChangeKind::SkipForecast),
            "end_template" => Some(PlanChangeKind::EndTemplate),
            "hypothetical_installment" => Some(PlanChangeKind::HypotheticalInstallment),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CategoryRecord {
    pub category_id: String,
    pub name: String,
    pub parent_category_id: Option<String>,
    pub metadata_json: Value,
    pub actor_id: String,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DailyPulseItem {
    pub transaction_id: String,
    pub transaction_date: NaiveDate,
    pub description: String,
    pub amount: Decimal,
    pub category_id: Option<String>,
    pub source: String,
    pub payment_status: String,
    pub account_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonthlySpendRow {
    pub month_ref: String,
    pub category_id: String,
    pub account_id: String,
    pub expenses: Decimal,
    pub expense_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CashflowRow {
    pub month_ref: String,
    /// Money actually entering the household: salary, transfers in, etc.
    /// Excludes `category_id = 'cashback'` events (which are bucketed in
    /// `expense_reduction`).
    pub income: Decimal,
    /// Gross outflows. Use `expenses - expense_reduction` for the net
    /// effective spend.
    pub expenses: Decimal,
    /// Cashback / refund credits that conceptually offset prior spend
    /// rather than represent new income. See ADR-0012.
    #[serde(default)]
    pub expense_reduction: Decimal,
    pub net: Decimal,
    /// Aggregate checking-account balance at the last day of the previous
    /// month, anchored on the latest snapshot ≤ that date. `None` when no
    /// usable anchor exists for at least one checking account, or when the
    /// caller didn't request balance anchoring (multi-month listings).
    #[serde(default)]
    pub opening_balance: Option<Decimal>,
    /// Aggregate checking-account balance at the last day of `month_ref`
    /// (or `today` for the current month). Same anchoring rules as
    /// `opening_balance`.
    #[serde(default)]
    pub closing_balance: Option<Decimal>,
}

/// Snapshot-anchored aggregate balance across all `account_type='checking'`
/// accounts at a given target date.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckingBalance {
    /// Sum of per-account balances at `target_date`.
    pub balance: Decimal,
    /// How many checking accounts contributed.
    pub accounts_considered: usize,
    /// Latest snapshot date across the accounts that were anchored. Useful
    /// to surface freshness in the UI (e.g. "âncora: snapshot YYYY-MM-DD").
    pub snapshot_anchor_date: Option<NaiveDate>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ForecastVsActualRow {
    pub forecast_id: String,
    pub month_ref: String,
    pub due_date: Option<NaiveDate>,
    pub description: String,
    pub account_id: Option<String>,
    pub category_id: Option<String>,
    pub forecast_amount: Decimal,
    pub actual_amount: Decimal,
    pub variance: Decimal,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CardSummaryRow {
    pub month_ref: String,
    pub account_id: String,
    pub total_charges: Decimal,
    /// Sum of `payment_status = 'pending'` rows in the cycle — money owed on
    /// the bill that has not yet been paid.
    pub open_amount: Decimal,
    /// Sum of `payment_status = 'installment'` rows in the cycle — future
    /// parcelas that don't belong to a bill yet. Surfaced separately from
    /// `open_amount` so a card's "what I owe now" stays distinct from
    /// "what I'm committed to in coming months".
    #[serde(default)]
    pub installments_future: Decimal,
    pub transaction_count: i64,
}

/// Split a comma-joined SQL aggregate (`GROUP_CONCAT` / `STRING_AGG`) into a
/// trimmed, sorted vec, dropping empty entries. Shared by both backends'
/// `audit_duplicate_transactions` so the dedup-group output format is defined
/// once.
pub fn split_csv_sorted(raw: &str) -> Vec<String> {
    let mut out: Vec<String> = raw
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    out.sort();
    out
}

/// A set of transactions that share the same dedup fingerprint
/// (`transaction_date`, `account_id`, `amount_cents`, normalised
/// `raw_description`) and therefore likely duplicate one real movement —
/// typically Pluggy re-assigning a new `transaction_id` across syncs. Used by
/// the `phai dedup --audit` report. See ADR-0025 and the runtime dedup in
/// `dedup_pluggy_duplicates`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DuplicateTransactionGroup {
    pub transaction_date: NaiveDate,
    pub account_id: Option<String>,
    pub amount: Decimal,
    /// Normalised (lower-cased, whitespace-trimmed) raw description.
    pub description: String,
    /// Number of rows sharing the fingerprint (always ≥ 2).
    pub count: i64,
    /// All transaction ids in the group, sorted for deterministic output. A
    /// cleanup keeps one canonical row (e.g. the earliest-created) and removes
    /// the rest — that step is intentionally separate from this audit.
    pub transaction_ids: Vec<String>,
    /// Distinct `source` values present in the group (e.g. `pluggy`, `ofx`).
    pub sources: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CardClosedTransactionRow {
    pub month_ref: String,
    pub account_id: String,
    pub transaction_id: String,
    pub transaction_date: NaiveDate,
    pub label: String,
    pub description: String,
    pub amount: Decimal,
    pub category_id: Option<String>,
    pub payment_status: String,
    pub metadata_json: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UncategorizedRow {
    pub transaction_id: String,
    pub transaction_date: NaiveDate,
    pub description: String,
    pub amount: Decimal,
    pub account_id: Option<String>,
    pub account_label: Option<String>,
    pub tx_type: String,
    pub category_source: String,
    pub payment_status: String,
    pub source: String,
    pub metadata_json: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransactionContextRow {
    pub transaction_id: String,
    pub transaction_date: NaiveDate,
    pub description: String,
    pub amount: Decimal,
    pub account_id: Option<String>,
    pub account_label: Option<String>,
    pub category_id: Option<String>,
    pub context: String,
    pub payment_status: String,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountSnapshotRecord {
    pub snapshot_id: String,
    pub account_id: String,
    pub snapshot_date: NaiveDate,
    pub balance: Option<Decimal>,
    pub credit_limit: Option<Decimal>,
    pub currency_code: Option<String>,
    pub source: String,
    pub actor_id: String,
    pub idempotency_key: String,
    pub metadata_json: Value,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CategoryBudgetRecord {
    pub budget_id: String,
    pub category_id: String,
    pub subcategory_id: Option<String>,
    pub month_ref: Option<String>,
    pub amount: Decimal,
    pub alert_threshold_pct: i64,
    pub actor_id: String,
    pub idempotency_key: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BudgetStatusRow {
    pub category_id: String,
    pub subcategory_id: Option<String>,
    pub month_ref: String,
    pub budget_amount: Decimal,
    pub actual_amount: Decimal,
    pub usage_pct: Decimal,
    pub projected_pct: Decimal,
    pub alert: bool,
    pub alert_threshold_pct: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditEvent {
    pub event_id: String,
    pub entity_type: String,
    pub entity_id: String,
    pub action: String,
    pub actor_id: String,
    pub event_timestamp: DateTime<Utc>,
    pub idempotency_key: String,
    pub diff_json: Value,
}

impl AuditEvent {
    pub fn from_entity(
        entity_type: &str,
        entity_id: &str,
        action: &str,
        actor_id: &str,
        idempotency_key: &str,
        diff_json: Value,
    ) -> Self {
        Self {
            event_id: Uuid::now_v7().to_string(),
            entity_type: entity_type.to_string(),
            entity_id: entity_id.to_string(),
            action: action.to_string(),
            actor_id: actor_id.to_string(),
            event_timestamp: Utc::now(),
            idempotency_key: idempotency_key.to_string(),
            diff_json,
        }
    }
}

impl DailyPulseItem {
    pub fn format_brl(&self) -> String {
        let sign = if self.amount.is_sign_negative() {
            "-"
        } else {
            "+"
        };
        let value = self.amount.abs().round_dp(2).to_string().replace('.', ",");
        format!("{sign}R$ {value}")
    }
}

pub fn decimal_from_str(value: &str) -> Result<Decimal> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(anyhow!("String vazia não pode ser parseada como decimal"));
    }
    let cleaned = match (trimmed.rfind('.'), trimmed.rfind(',')) {
        (Some(dot), Some(comma)) if dot > comma => trimmed.replace(',', ""),
        (Some(_), Some(_)) => trimmed.replace('.', "").replace(',', "."),
        (None, Some(_)) => trimmed.replace('.', "").replace(',', "."),
        _ => trimmed.to_string(),
    };
    Decimal::from_str(&cleaned).with_context(|| format!("Falha ao parsear decimal '{value}'"))
}

pub fn json_object_or_empty(value: Option<Value>) -> Value {
    value.unwrap_or_else(|| json!({}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checking_account_type_covers_bank_and_checking() {
        assert!(is_checking_account_type("checking"));
        assert!(is_checking_account_type("bank")); // Pluggy's name for checking
        assert!(!is_checking_account_type("credit"));
        assert!(!is_checking_account_type("unknown"));
    }

    #[test]
    fn parse_datetime_rfc3339_millis() {
        let dt = parse_datetime_or_now(Some("2026-04-15T12:00:00.000Z"));
        assert_eq!(
            dt.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            "2026-04-15T12:00:00.000Z"
        );
    }

    #[test]
    fn parse_datetime_rfc3339_micros() {
        // Microsecond-precision RFC3339 like "2026-04-15T12:30:45.123456Z".
        let dt = parse_datetime_or_now(Some("2026-04-15T12:30:45.123456Z"));
        assert_eq!(dt.year(), 2026);
        assert_eq!(dt.month(), 4);
        assert_eq!(dt.hour(), 12);
        assert_eq!(dt.minute(), 30);
        assert_eq!(dt.second(), 45);
        assert_ne!(dt, Utc::now()); // must NOT have fallen back to now()
    }

    #[test]
    fn parse_datetime_falls_back_on_none() {
        let before = Utc::now();
        let dt = parse_datetime_or_now(None);
        assert!(dt >= before);
    }

    #[test]
    fn parse_datetime_falls_back_on_empty_string() {
        let before = Utc::now();
        let dt = parse_datetime_or_now(Some(""));
        assert!(dt >= before);
    }

    #[test]
    fn parse_datetime_falls_back_on_whitespace() {
        let before = Utc::now();
        let dt = parse_datetime_or_now(Some("   "));
        assert!(dt >= before);
    }

    #[test]
    fn parse_datetime_falls_back_on_invalid_format() {
        let before = Utc::now();
        let dt = parse_datetime_or_now(Some("2026-04-15 12:00:00 UTC"));
        assert!(dt >= before);
    }

    #[test]
    fn decimal_from_str_accepts_us_thousands_format() {
        assert_eq!(
            decimal_from_str("1,234.56").unwrap(),
            Decimal::new(123456, 2)
        );
        assert_eq!(
            decimal_from_str("1.234,56").unwrap(),
            Decimal::new(123456, 2)
        );
    }

    use chrono::Datelike;
    use chrono::Timelike;
}
