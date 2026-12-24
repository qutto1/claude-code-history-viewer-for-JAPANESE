//! Dated rate periods of the frontend's price table.
//!
//! A model entry of `src/data/model-pricing.json` may carry `earlierRates`:
//! rate sets that each applied up to and including an `until` date (**UTC**
//! calendar day); the entry's own rates are the ones after the last `until`.
//! Prices belong to the frontend, so only the dates are read here:
//! [`rate_period_until`] decides which period a request falls in, and the
//! stats aggregation keys its context buckets by that value
//! (`ModelContextStats::rates_until`), which the frontend prices.
//!
//! The dates come from the table, never from code. The table is embedded at
//! compile time, so no in-memory cache can hold buckets cut at other
//! boundaries.
//!
//! `ratePeriodUntil` in `src/components/AnalyticsDashboard/utils/calculations.ts`
//! is the same rule for a single message; `src/test/fixtures/ratePeriods.json`
//! holds the cases both sides are tested against.

use chrono::{DateTime, NaiveDate, Utc};
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::OnceLock;

/// The frontend's price table, the file it imports.
const PRICE_TABLE_JSON: &str = include_str!("../../../../src/data/model-pricing.json");

#[derive(Deserialize)]
struct PriceTable {
    models: HashMap<String, Entry>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    /// Ascending by `until`.
    #[serde(default)]
    earlier_rates: Vec<Period>,
}

#[derive(Deserialize)]
struct Period {
    until: String,
}

/// A model key of the table and its `earlierRates` boundaries, ascending.
/// Empty for a model whose price never changed.
struct ModelPeriods {
    key: String,
    untils: Vec<(NaiveDate, &'static str)>,
}

/// Every model key of the table, the longest first.
fn models() -> &'static [ModelPeriods] {
    static MODELS: OnceLock<Vec<ModelPeriods>> = OnceLock::new();
    MODELS.get_or_init(|| {
        let table: PriceTable =
            serde_json::from_str(PRICE_TABLE_JSON).expect("src/data/model-pricing.json");
        let mut models: Vec<ModelPeriods> = table
            .models
            .into_iter()
            .map(|(key, entry)| ModelPeriods {
                key,
                untils: entry
                    .earlier_rates
                    .into_iter()
                    .map(|period| {
                        let date = NaiveDate::parse_from_str(&period.until, "%Y-%m-%d")
                            .expect("earlierRates.until in src/data/model-pricing.json");
                        // Leaked once per process: a handful of dates.
                        (date, &*period.until.leak())
                    })
                    .collect(),
            })
            .collect();
        models.sort_by_key(|model| std::cmp::Reverse(model.key.len()));
        models
    })
}

/// `normalizeModelName` in `calculations.ts`, then the last `/` segment:
/// trimmed, lower-case, without a final bracket group (`claude-opus-5-5[1m]`
/// carries a client-side marker).
fn model_segment(model_name: &str) -> String {
    let name = model_name.trim().to_lowercase();
    let name = match name.strip_suffix(']').and_then(|body| {
        let after_last_close = body.rfind(']').map_or(0, |index| index + 1);
        let open = body[after_last_close..].find('[')?;
        Some(after_last_close + open)
    }) {
        Some(open) => &name[..open],
        None => name.as_str(),
    };
    name.rsplit('/').next().unwrap_or(name).to_string()
}

/// `matchesModelKey`: the segment is the key or the key plus `-`, `@`, `:`.
fn matches_model_key(segment: &str, key: &str) -> bool {
    segment
        .strip_prefix(key)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(['-', '@', ':']))
}

/// The `until` of the earlier rate period a request of `model_name` made at
/// `timestamp` is priced in: the first one on or after its UTC calendar day.
/// `None` for the entry's own (latest) rates, and for a request without a
/// timestamp. The longest matching key owns the model, with periods or
/// without (`gemini-2.5-flash-lite` is not `gemini-2.5-flash`).
pub(super) fn rate_period_until(
    model_name: &str,
    timestamp: Option<DateTime<Utc>>,
) -> Option<&'static str> {
    let day = timestamp?.date_naive();
    let segment = model_segment(model_name);
    let model = models()
        .iter()
        .find(|model| matches_model_key(&segment, &model.key))?;
    model
        .untils
        .iter()
        .find(|(until, _)| day <= *until)
        .map(|&(_, text)| text)
}

/// The static copy of an `until` read back from a serialized context bucket.
/// One that is not a boundary of the embedded table is read as "own rates".
pub(super) fn intern_rates_until(until: &str) -> Option<&'static str> {
    models()
        .iter()
        .flat_map(|model| &model.untils)
        .find(|(_, text)| *text == until)
        .map(|&(_, text)| text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::stats::parse_timestamp_utc;

    #[derive(Deserialize)]
    struct Case {
        model: String,
        timestamp: Option<String>,
        until: Option<String>,
    }

    #[test]
    fn picks_the_period_the_frontend_picks() {
        let cases: Vec<Case> = serde_json::from_str(include_str!(
            "../../../../src/test/fixtures/ratePeriods.json"
        ))
        .expect("shared cases");
        assert!(!cases.is_empty());
        for case in cases {
            let timestamp = case.timestamp.as_deref().and_then(parse_timestamp_utc);
            assert_eq!(
                rate_period_until(&case.model, timestamp),
                case.until.as_deref(),
                "{} at {:?}",
                case.model,
                case.timestamp
            );
        }
    }

    #[test]
    fn interns_only_the_boundaries_of_the_table() {
        assert_eq!(intern_rates_until("2026-11-30"), Some("2026-11-30"));
        assert_eq!(intern_rates_until("1999-01-01"), None);
    }
}
