use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use chrono::DateTime;
use serde::Deserialize;

const RAW_PRICING_CATALOG_JSON: &str = include_str!("../../../../shared/pricing-catalog.json");

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelPrice {
    pub input_per_million: f64,
    pub cache_read_per_million: f64,
    pub output_per_million: f64,
    pub long_context_threshold: Option<u64>,
    pub long_input_per_million: Option<f64>,
    pub long_cache_read_per_million: Option<f64>,
    pub long_output_per_million: Option<f64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RuleMatch {
    any_contains: Option<Vec<String>>,
    any_prefix: Option<Vec<String>>,
    all_tokens: Option<Vec<String>>,
    any_token: Option<Vec<String>>,
    exact_or_space_prefix: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PricingRule {
    #[allow(dead_code)]
    id: String,
    #[serde(rename = "match")]
    rule_match: RuleMatch,
    price: Option<ModelPrice>,
    cutoff: Option<String>,
    price_before: Option<ModelPrice>,
    price_after: Option<ModelPrice>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PricingCatalogJson {
    #[allow(dead_code)]
    version: u32,
    cutoffs: HashMap<String, String>,
    leading_noise: Vec<String>,
    trailing_noise: Vec<String>,
    gemini4_codenames: HashMap<String, String>,
    #[serde(default)]
    model_enums: HashMap<String, String>,
    rules: Vec<PricingRule>,
}

struct CompiledCatalog {
    leading_noise: HashSet<String>,
    trailing_noise: HashSet<String>,
    gemini4_codenames: HashMap<String, String>,
    cutoff_timestamps_ms: HashMap<String, i64>,
    model_enums: HashMap<i64, String>,
    model_enum_values: HashSet<String>,
    rules: Vec<PricingRule>,
}

fn catalog() -> &'static CompiledCatalog {
    static INSTANCE: OnceLock<CompiledCatalog> = OnceLock::new();
    INSTANCE.get_or_init(|| {
        let parsed: PricingCatalogJson =
            serde_json::from_str(RAW_PRICING_CATALOG_JSON).expect("valid pricing-catalog.json");

        let mut cutoff_timestamps_ms = HashMap::new();
        for (k, iso) in &parsed.cutoffs {
            if let Ok(dt) = DateTime::parse_from_rfc3339(iso) {
                cutoff_timestamps_ms.insert(k.clone(), dt.timestamp_millis());
            }
        }

        let mut model_enums = HashMap::new();
        let mut model_enum_values = HashSet::new();
        for (k, v) in &parsed.model_enums {
            if let Ok(id) = k.parse::<i64>() {
                if id > 0 && !v.is_empty() {
                    model_enums.insert(id, v.clone());
                    model_enum_values.insert(v.clone());
                }
            }
        }

        CompiledCatalog {
            leading_noise: parsed.leading_noise.into_iter().collect(),
            trailing_noise: parsed.trailing_noise.into_iter().collect(),
            gemini4_codenames: parsed.gemini4_codenames,
            cutoff_timestamps_ms,
            model_enums,
            model_enum_values,
            rules: parsed.rules,
        }
    })
}

pub fn known_model_enums() -> &'static HashMap<i64, String> {
    &catalog().model_enums
}

pub fn is_known_model_enum_value(value: &str) -> bool {
    catalog().model_enum_values.contains(value)
}

fn is_all_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

pub fn normalize_pricing_key(raw_model: &str) -> String {
    let trimmed = raw_model.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        return String::new();
    }

    let cat = catalog();
    let mut tokens: Vec<&str> = trimmed
        .split(|c: char| matches!(c, '/' | '-' | '_' | '(' | ')') || c.is_whitespace())
        .filter(|tok| !tok.is_empty())
        .collect();

    while tokens.len() > 1 && cat.leading_noise.contains(tokens[0]) {
        tokens.remove(0);
    }

    while tokens.len() > 1 {
        let last = tokens[tokens.len() - 1];
        let is_eight_digit_date = last.len() == 8 && is_all_digits(last);
        if is_eight_digit_date || cat.trailing_noise.contains(last) {
            tokens.pop();
        } else {
            break;
        }
    }

    let mut merged: Vec<String> = Vec::with_capacity(tokens.len());
    let mut i = 0;
    while i < tokens.len() {
        let tok = tokens[i];
        if i + 1 < tokens.len()
            && is_all_digits(tok)
            && is_all_digits(tokens[i + 1])
            && tokens[i + 1].len() == 1
        {
            merged.push(format!("{tok}.{}", tokens[i + 1]));
            i += 2;
        } else {
            merged.push(tok.to_string());
            i += 1;
        }
    }

    let joined = merged.join(" ");
    cat.gemini4_codenames
        .get(&joined)
        .cloned()
        .unwrap_or(joined)
}

fn is_gemini4_normalized_key(key: &str) -> bool {
    key.starts_with("gemini 4")
        || key.contains("gemini 4")
        || key.contains("neon")
        || key.contains("hydrogen")
        || key.contains("carbon")
        || key.contains("argon")
}

pub fn is_gemini4_model(raw_model: Option<&str>) -> bool {
    let Some(raw) = raw_model else {
        return false;
    };
    let key = normalize_pricing_key(raw);
    if key.is_empty() {
        return false;
    }
    if key.contains("claude")
        || key.contains("gpt")
        || key.starts_with("o1")
        || key.starts_with("o3")
        || key.starts_with("o4")
    {
        return false;
    }
    is_gemini4_normalized_key(&key)
}

pub fn is_gemini_quota_family(raw_model: &str) -> bool {
    let key = normalize_pricing_key(raw_model);
    if key.is_empty() {
        return false;
    }
    if key.contains("claude")
        || key.contains("gpt")
        || key.starts_with("o1")
        || key.starts_with("o3")
        || key.starts_with("o4")
    {
        return false;
    }
    key.contains("gemini") || is_gemini4_normalized_key(&key)
}

fn rule_matches(key: &str, tokens: &HashSet<&str>, m: &RuleMatch) -> bool {
    if let Some(ref any_contains) = m.any_contains {
        if !any_contains.iter().any(|s| key.contains(s.as_str())) {
            return false;
        }
    }
    if let Some(ref any_prefix) = m.any_prefix {
        if !any_prefix.iter().any(|p| key.starts_with(p.as_str())) {
            return false;
        }
    }
    if let Some(ref all_tokens) = m.all_tokens {
        if !all_tokens.iter().all(|t| tokens.contains(t.as_str())) {
            return false;
        }
    }
    if let Some(ref any_token) = m.any_token {
        if !any_token.iter().any(|t| tokens.contains(t.as_str())) {
            return false;
        }
    }
    if let Some(ref exact_or_space) = m.exact_or_space_prefix {
        if key != exact_or_space && !key.starts_with(&format!("{exact_or_space} ")) {
            return false;
        }
    }
    true
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EffectiveRates {
    pub input: f64,
    pub cache_read: f64,
    pub output: f64,
}

pub fn effective_rates(price: &ModelPrice, request_total_input: u64) -> EffectiveRates {
    if let (Some(threshold), Some(li), Some(lc), Some(lo)) = (
        price.long_context_threshold,
        price.long_input_per_million,
        price.long_cache_read_per_million,
        price.long_output_per_million,
    ) {
        if request_total_input > threshold {
            return EffectiveRates {
                input: li,
                cache_read: lc,
                output: lo,
            };
        }
    }
    EffectiveRates {
        input: price.input_per_million,
        cache_read: price.cache_read_per_million,
        output: price.output_per_million,
    }
}

pub fn cost_usd(price: &ModelPrice, uncached_input: u64, cache_read: u64, output: u64) -> f64 {
    let rates = effective_rates(price, uncached_input.saturating_add(cache_read));
    (uncached_input as f64 * rates.input) / 1_000_000.0
        + (cache_read as f64 * rates.cache_read) / 1_000_000.0
        + (output as f64 * rates.output) / 1_000_000.0
}

pub fn cache_savings_usd(price: &ModelPrice, cache_read: u64, uncached_input: u64) -> f64 {
    if cache_read == 0 {
        return 0.0;
    }
    let rates = effective_rates(price, uncached_input.saturating_add(cache_read));
    let saved_per_million = (rates.input - rates.cache_read).max(0.0);
    (cache_read as f64 * saved_per_million) / 1_000_000.0
}

pub fn price_for(model: &str, timestamp_ms: i64) -> Option<ModelPrice> {
    let key = normalize_pricing_key(model);
    if key.is_empty() {
        return None;
    }
    let tokens: HashSet<&str> = key.split(' ').filter(|s| !s.is_empty()).collect();
    let cat = catalog();

    for rule in &cat.rules {
        if !rule_matches(&key, &tokens, &rule.rule_match) {
            continue;
        }
        if let (Some(cutoff_key), Some(before), Some(after)) = (
            rule.cutoff.as_deref(),
            rule.price_before.as_ref(),
            rule.price_after.as_ref(),
        ) {
            if let Some(&cutoff_ms) = cat.cutoff_timestamps_ms.get(cutoff_key) {
                return Some(if timestamp_ms >= cutoff_ms {
                    after.clone()
                } else {
                    before.clone()
                });
            }
            return Some(before.clone());
        }
        if let Some(ref p) = rule.price {
            return Some(p.clone());
        }
    }
    None
}

pub fn display_name(raw_model: &str) -> String {
    let trimmed = raw_model.trim();
    if trimmed.is_empty() {
        return "Unknown".to_string();
    }
    if trimmed.contains(' ') {
        return trimmed.to_string();
    }
    let parts: Vec<&str> = trimmed.split('-').filter(|p| !p.is_empty()).collect();
    let mut rendered: Vec<String> = Vec::with_capacity(parts.len());
    let mut i = 0;
    while i < parts.len() {
        let part = parts[i];
        let lower = part.to_ascii_lowercase();
        if i + 1 < parts.len()
            && is_all_digits(part)
            && is_all_digits(parts[i + 1])
            && parts[i + 1].len() == 1
        {
            rendered.push(format!("{part}.{}", parts[i + 1]));
            i += 2;
        } else if lower == "gpt" {
            rendered.push("GPT".to_string());
            i += 1;
        } else if lower == "xhigh" {
            rendered.push("XHigh".to_string());
            i += 1;
        } else if lower.starts_with('o') && lower.len() >= 2 && is_all_digits(&lower[1..]) {
            rendered.push(lower);
            i += 1;
        } else {
            let mut chars = part.chars();
            if let Some(first) = chars.next() {
                let mut s = first.to_uppercase().to_string();
                s.push_str(chars.as_str());
                rendered.push(s);
            }
            i += 1;
        }
    }
    rendered.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct ParityCase {
        model: String,
        at: String,
        #[serde(default)]
        unpriced: bool,
        input: Option<f64>,
        cache_read: Option<f64>,
        output: Option<f64>,
        long_context_threshold: Option<u64>,
        long_input: Option<f64>,
        long_cache_read: Option<f64>,
        long_output: Option<f64>,
    }

    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct CatalogParityWrapper {
        parity_cases: Vec<ParityCase>,
        model_enums: HashMap<String, String>,
    }

    #[test]
    fn shared_pricing_catalog_passes_all_parity_cases() {
        let wrapper: CatalogParityWrapper =
            serde_json::from_str(RAW_PRICING_CATALOG_JSON).expect("parse parityCases");
        assert!(wrapper.parity_cases.len() >= 25);

        for tc in &wrapper.parity_cases {
            let at_ms = DateTime::parse_from_rfc3339(&tc.at)
                .expect("valid RFC3339 timestamp")
                .timestamp_millis();
            let price = price_for(&tc.model, at_ms);

            if tc.unpriced {
                assert!(price.is_none(), "expected {} to be unpriced", tc.model);
                continue;
            }

            let price = price.unwrap_or_else(|| panic!("expected price for {} at {}", tc.model, tc.at));
            assert_eq!(Some(price.input_per_million), tc.input, "{}", tc.model);
            assert_eq!(Some(price.cache_read_per_million), tc.cache_read, "{}", tc.model);
            assert_eq!(Some(price.output_per_million), tc.output, "{}", tc.model);
            assert_eq!(price.long_context_threshold, tc.long_context_threshold, "{}", tc.model);
            assert_eq!(price.long_input_per_million, tc.long_input, "{}", tc.model);
            assert_eq!(price.long_cache_read_per_million, tc.long_cache_read, "{}", tc.model);
            assert_eq!(price.long_output_per_million, tc.long_output, "{}", tc.model);
        }

        // Verify all modelEnums loaded 1-to-1
        assert_eq!(known_model_enums().len(), wrapper.model_enums.len());
    }

    #[test]
    fn normalization_display_and_long_context_match_swift_and_ts() {
        assert_eq!(
            normalize_pricing_key("models/gemini-2.5-pro-preview-20250514"),
            "gemini 2.5 pro"
        );
        assert_eq!(normalize_pricing_key("Orchestrator (Neon-n)"), "gemini 4 neon");
        assert_eq!(normalize_pricing_key("claude-opus-4-6-high"), "claude opus 4.6");

        assert!(is_gemini4_model(Some("gemini-4-neon-high")));
        assert!(is_gemini4_model(Some("Orchestrator (Carbon)")));
        assert!(!is_gemini4_model(Some("claude-opus-4-6")));
        assert!(!is_gemini4_model(None));

        assert!(is_gemini_quota_family("gemini-3-pro"));
        assert!(is_gemini_quota_family("hydrogen"));
        assert!(!is_gemini_quota_family("claude-sonnet-4-5"));

        assert_eq!(display_name("gpt-5-4-mini"), "GPT 5.4 Mini");
        assert_eq!(display_name("claude-opus-4-6-xhigh"), "Claude Opus 4.6 XHigh");
        assert_eq!(display_name("o3-pro"), "o3 Pro");
        assert_eq!(display_name("Orchestrator (Neon)"), "Orchestrator (Neon)");
        assert_eq!(display_name("  "), "Unknown");

        let at_ms = DateTime::parse_from_rfc3339("2026-11-30T00:00:00Z")
            .unwrap()
            .timestamp_millis();
        let g3pro = price_for("gemini-3-pro", at_ms).unwrap();
        let std_cost = cost_usd(&g3pro, 100_000, 100_000, 10_000);
        assert!((std_cost - (0.2 + 0.02 + 0.12)).abs() < 1e-9);
        let long_cost = cost_usd(&g3pro, 150_000, 100_000, 10_000);
        assert!((long_cost - (0.6 + 0.04 + 0.18)).abs() < 1e-9);
    }
}
