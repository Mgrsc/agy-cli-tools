use crate::paths::AppPaths;
use anyhow::{Context, Result};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::time::Duration;

const LITELLM_PRICING_URL: &str =
    "https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json";
const OPENROUTER_MODELS_URL: &str = "https://openrouter.ai/api/v1/models";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ModelPrice {
    pub input_per_million: f64,
    pub cache_read_per_million: f64,
    #[serde(default)]
    pub cache_write_per_million: f64,
    pub output_per_million: f64,
    #[serde(default)]
    pub long_context_threshold: Option<u64>,
    #[serde(default)]
    pub long_input_per_million: Option<f64>,
    #[serde(default)]
    pub long_cache_read_per_million: Option<f64>,
    #[serde(default)]
    pub long_output_per_million: Option<f64>,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct CustomPricingFile {
    #[serde(default)]
    pub models: BTreeMap<String, ModelPrice>,
    #[serde(default)]
    pub aliases: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct CachedPricingFile {
    #[serde(default)]
    pub synced_at: String,
    #[serde(default)]
    pub source_url: String,
    #[serde(default)]
    pub models: BTreeMap<String, ModelPrice>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ResolvedPrice {
    pub matched_key: String,
    pub source: String,
    pub price: ModelPrice,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct CostEstimate {
    pub input_cost: f64,
    pub cache_read_cost: f64,
    pub output_cost: f64,
    pub total_cost: f64,
    pub priced: bool,
    pub source: String,
    pub matched_key: String,
}

#[derive(Clone, Debug)]
pub struct PricingEngine {
    pub custom: CustomPricingFile,
    pub cached: CachedPricingFile,
    pub builtin: BTreeMap<String, ModelPrice>,
    pub builtin_aliases: BTreeMap<String, String>,
}

impl PricingEngine {
    pub fn load(paths: &AppPaths) -> Self {
        let custom = fs::read_to_string(&paths.pricing_custom)
            .ok()
            .and_then(|raw| serde_json::from_str::<CustomPricingFile>(&raw).ok())
            .unwrap_or_default();

        let cached = fs::read_to_string(&paths.pricing_cache)
            .ok()
            .and_then(|raw| serde_json::from_str::<CachedPricingFile>(&raw).ok())
            .unwrap_or_default();

        Self {
            custom,
            cached,
            builtin: builtin_prices(),
            builtin_aliases: builtin_aliases(),
        }
    }

    pub fn save_custom(&self, paths: &AppPaths) -> Result<()> {
        let body = serde_json::to_string_pretty(&self.custom)?;
        crate::fs_atomic::write_atomic_private(&paths.pricing_custom, body.as_bytes())
    }

    pub fn set_custom_price(
        &mut self,
        paths: &AppPaths,
        model: &str,
        price: ModelPrice,
    ) -> Result<()> {
        let key = model.trim().to_lowercase();
        if key.is_empty() {
            anyhow::bail!("model name must not be empty");
        }
        validate_model_price(&price)?;
        self.custom.models.insert(key, price);
        self.save_custom(paths)
    }

    pub fn remove_custom_price(&mut self, paths: &AppPaths, model: &str) -> Result<bool> {
        let key = model.trim().to_lowercase();
        let existed = self.custom.models.remove(&key).is_some();
        self.save_custom(paths)?;
        Ok(existed)
    }

    pub fn resolve(&self, raw_model: &str) -> Option<ResolvedPrice> {
        let raw = raw_model.trim().to_lowercase();
        if raw.is_empty() || raw.starts_with("model_placeholder") {
            return None;
        }
        let family = normalize_model_family(&raw);
        let candidates = [raw.as_str(), family.as_str()];

        for cand in candidates {
            if let Some(p) = self.custom.models.get(cand) {
                return Some(ResolvedPrice {
                    matched_key: cand.to_string(),
                    source: "custom".to_string(),
                    price: p.clone(),
                });
            }
            if let Some(alias_target) = self.custom.aliases.get(cand) {
                if let Some(resolved) = self.resolve_without_custom_alias(alias_target) {
                    return Some(ResolvedPrice {
                        matched_key: format!("{cand} -> {}", resolved.matched_key),
                        source: format!("custom-alias({})", resolved.source),
                        price: resolved.price,
                    });
                }
            }
        }

        self.resolve_without_custom_alias(&raw)
    }

    fn resolve_without_custom_alias(&self, raw_model: &str) -> Option<ResolvedPrice> {
        let raw = raw_model.trim().to_lowercase();
        let family = normalize_model_family(&raw);

        for cand in [raw.as_str(), family.as_str()] {
            if let Some(p) = self.cached.models.get(cand) {
                return Some(ResolvedPrice {
                    matched_key: cand.to_string(),
                    source: "synced".to_string(),
                    price: p.clone(),
                });
            }
        }

        for cand in [raw.as_str(), family.as_str()] {
            if let Some(target) = self.builtin_aliases.get(cand) {
                if let Some(p) = self.cached.models.get(target) {
                    return Some(ResolvedPrice {
                        matched_key: target.clone(),
                        source: "synced-alias".to_string(),
                        price: p.clone(),
                    });
                }
                if let Some(p) = self.builtin.get(target) {
                    return Some(ResolvedPrice {
                        matched_key: target.clone(),
                        source: "builtin-estimate".to_string(),
                        price: p.clone(),
                    });
                }
            }
            if let Some(p) = self.builtin.get(cand) {
                return Some(ResolvedPrice {
                    matched_key: cand.to_string(),
                    source: "builtin-estimate".to_string(),
                    price: p.clone(),
                });
            }
        }

        for (k, p) in &self.builtin {
            if family.len() >= 4 && family.starts_with(k) {
                return Some(ResolvedPrice {
                    matched_key: k.clone(),
                    source: "builtin-estimate".to_string(),
                    price: p.clone(),
                });
            }
        }

        None
    }

    pub fn estimate_with_resolved(
        resolved: Option<&ResolvedPrice>,
        input_tokens: u64,
        cache_read_tokens: u64,
        output_tokens: u64,
    ) -> CostEstimate {
        let Some(resolved) = resolved else {
            return CostEstimate {
                priced: false,
                source: "unpriced".to_string(),
                ..CostEstimate::default()
            };
        };

        let p = &resolved.price;
        let prompt_total = input_tokens.saturating_add(cache_read_tokens);
        let is_long = p
            .long_context_threshold
            .map(|th| prompt_total > th)
            .unwrap_or(false);

        let in_rate = if is_long {
            p.long_input_per_million.unwrap_or(p.input_per_million)
        } else {
            p.input_per_million
        };
        let cache_rate = if is_long {
            p.long_cache_read_per_million
                .unwrap_or(p.cache_read_per_million)
        } else {
            p.cache_read_per_million
        };
        let out_rate = if is_long {
            p.long_output_per_million.unwrap_or(p.output_per_million)
        } else {
            p.output_per_million
        };

        let input_cost = (input_tokens as f64 / 1_000_000.0) * in_rate;
        let cache_read_cost = (cache_read_tokens as f64 / 1_000_000.0) * cache_rate;
        let output_cost = (output_tokens as f64 / 1_000_000.0) * out_rate;

        CostEstimate {
            input_cost,
            cache_read_cost,
            output_cost,
            total_cost: input_cost + cache_read_cost + output_cost,
            priced: true,
            source: resolved.source.clone(),
            matched_key: resolved.matched_key.clone(),
        }
    }

    pub fn estimate_request(
        &self,
        model: &str,
        input_tokens: u64,
        cache_read_tokens: u64,
        output_tokens: u64,
    ) -> CostEstimate {
        let resolved = self.resolve(model);
        Self::estimate_with_resolved(resolved.as_ref(), input_tokens, cache_read_tokens, output_tokens)
    }

    pub fn sync_from_online(paths: &AppPaths) -> Result<CachedPricingFile> {
        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(15))
            .user_agent("agy-stats/0.1")
            .build()
            .context("failed to build http client")?;

        let (source_url, models) = match fetch_litellm_prices(&client) {
            Ok(m) if !m.is_empty() => (LITELLM_PRICING_URL.to_string(), m),
            _ => {
                let m = fetch_openrouter_prices(&client)
                    .context("failed to fetch pricing from both LiteLLM and OpenRouter")?;
                (OPENROUTER_MODELS_URL.to_string(), m)
            }
        };

        let cached = CachedPricingFile {
            synced_at: Utc::now().to_rfc3339(),
            source_url,
            models,
        };

        let body = serde_json::to_string_pretty(&cached)?;
        crate::fs_atomic::write_atomic_private(&paths.pricing_cache, body.as_bytes())?;
        Ok(cached)
    }
}

fn validate_rate(label: &str, value: f64) -> Result<()> {
    if !value.is_finite() || value < 0.0 {
        anyhow::bail!("{label} must be a finite non-negative number");
    }
    Ok(())
}

fn validate_model_price(price: &ModelPrice) -> Result<()> {
    validate_rate("input_per_million", price.input_per_million)?;
    validate_rate("cache_read_per_million", price.cache_read_per_million)?;
    validate_rate("cache_write_per_million", price.cache_write_per_million)?;
    validate_rate("output_per_million", price.output_per_million)?;
    if let Some(v) = price.long_input_per_million {
        validate_rate("long_input_per_million", v)?;
    }
    if let Some(v) = price.long_cache_read_per_million {
        validate_rate("long_cache_read_per_million", v)?;
    }
    if let Some(v) = price.long_output_per_million {
        validate_rate("long_output_per_million", v)?;
    }
    Ok(())
}

pub fn normalize_model_family(raw: &str) -> String {
    let mut s = raw.trim().to_lowercase();
    if let Some((_, rhs)) = s.rsplit_once('/') {
        s = rhs.to_string();
    }
    for suffix in [
        "-tiered-xhigh",
        "-tiered-high",
        "-tiered-medium",
        "-tiered-low",
        "-xhigh",
        "-high",
        "-medium",
        "-low",
        "-thinking",
        "-preview",
    ] {
        if let Some(stripped) = s.strip_suffix(suffix) {
            s = stripped.to_string();
        }
    }
    s
}

fn fetch_litellm_prices(
    client: &reqwest::blocking::Client,
) -> Result<BTreeMap<String, ModelPrice>> {
    let payload: Value = client
        .get(LITELLM_PRICING_URL)
        .send()?
        .error_for_status()?
        .json()?;

    let mut out = BTreeMap::new();
    let Some(map) = payload.as_object() else {
        return Ok(out);
    };

    for (raw_name, val) in map {
        let Some(obj) = val.as_object() else {
            continue;
        };
        let input_per_tok = obj
            .get("input_cost_per_token")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        let output_per_tok = obj
            .get("output_cost_per_token")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        if input_per_tok <= 0.0 && output_per_tok <= 0.0 {
            continue;
        }
        let cache_read_per_tok = obj
            .get("cache_read_input_token_cost")
            .and_then(Value::as_f64)
            .unwrap_or(input_per_tok * 0.1);
        let cache_write_per_tok = obj
            .get("cache_creation_input_token_cost")
            .and_then(Value::as_f64)
            .unwrap_or(input_per_tok * 1.25);

        let key = raw_name.to_lowercase();
        let short_key = key
            .rsplit_once('/')
            .map(|(_, r)| r.to_string())
            .unwrap_or_else(|| key.clone());

        let price = ModelPrice {
            input_per_million: round6(input_per_tok * 1_000_000.0),
            cache_read_per_million: round6(cache_read_per_tok * 1_000_000.0),
            cache_write_per_million: round6(cache_write_per_tok * 1_000_000.0),
            output_per_million: round6(output_per_tok * 1_000_000.0),
            long_context_threshold: obj
                .get("input_cost_per_token_above_200k_tokens")
                .and_then(Value::as_f64)
                .map(|_| 200_000),
            long_input_per_million: obj
                .get("input_cost_per_token_above_200k_tokens")
                .and_then(Value::as_f64)
                .map(|v| round6(v * 1_000_000.0)),
            long_cache_read_per_million: obj
                .get("cache_read_input_token_cost_above_200k_tokens")
                .and_then(Value::as_f64)
                .map(|v| round6(v * 1_000_000.0)),
            long_output_per_million: obj
                .get("output_cost_per_token_above_200k_tokens")
                .and_then(Value::as_f64)
                .map(|v| round6(v * 1_000_000.0)),
            note: Some("Synced from LiteLLM".to_string()),
        };

        out.entry(short_key).or_insert_with(|| price.clone());
        out.insert(key, price);
    }

    Ok(out)
}

fn fetch_openrouter_prices(
    client: &reqwest::blocking::Client,
) -> Result<BTreeMap<String, ModelPrice>> {
    let payload: Value = client
        .get(OPENROUTER_MODELS_URL)
        .send()?
        .error_for_status()?
        .json()?;

    let mut out = BTreeMap::new();
    let Some(arr) = payload.get("data").and_then(Value::as_array) else {
        return Ok(out);
    };

    for item in arr {
        let Some(id) = item.get("id").and_then(Value::as_str) else {
            continue;
        };
        let Some(pricing) = item.get("pricing").and_then(Value::as_object) else {
            continue;
        };
        let parse_num = |k: &str| -> f64 {
            pricing
                .get(k)
                .and_then(|v| {
                    v.as_str()
                        .and_then(|s| s.parse::<f64>().ok())
                        .or_else(|| v.as_f64())
                })
                .unwrap_or(0.0)
        };
        let input_per_tok = parse_num("prompt");
        let output_per_tok = parse_num("completion");
        if input_per_tok <= 0.0 && output_per_tok <= 0.0 {
            continue;
        }
        let cache_read_per_tok = {
            let v = parse_num("input_cache_read");
            if v > 0.0 {
                v
            } else {
                input_per_tok * 0.1
            }
        };
        let cache_write_per_tok = {
            let v = parse_num("input_cache_write");
            if v > 0.0 {
                v
            } else {
                input_per_tok * 1.25
            }
        };

        let key = id.to_lowercase();
        let short_key = key
            .rsplit_once('/')
            .map(|(_, r)| r.to_string())
            .unwrap_or_else(|| key.clone());
        let price = ModelPrice {
            input_per_million: round6(input_per_tok * 1_000_000.0),
            cache_read_per_million: round6(cache_read_per_tok * 1_000_000.0),
            cache_write_per_million: round6(cache_write_per_tok * 1_000_000.0),
            output_per_million: round6(output_per_tok * 1_000_000.0),
            long_context_threshold: None,
            long_input_per_million: None,
            long_cache_read_per_million: None,
            long_output_per_million: None,
            note: Some("Synced from OpenRouter".to_string()),
        };
        out.entry(short_key).or_insert_with(|| price.clone());
        out.insert(key, price);
    }

    Ok(out)
}

fn round6(v: f64) -> f64 {
    (v * 1_000_000.0).round() / 1_000_000.0
}

fn builtin_prices() -> BTreeMap<String, ModelPrice> {
    let mut m = BTreeMap::new();
    m.insert(
        "gemini-4-neon".to_string(),
        ModelPrice {
            input_per_million: 3.00,
            cache_read_per_million: 0.15,
            cache_write_per_million: 3.75,
            output_per_million: 15.00,
            long_context_threshold: None,
            long_input_per_million: None,
            long_cache_read_per_million: None,
            long_output_per_million: None,
            note: Some("Google Gemini 4 Neon paid tier (95% cache read discount)".to_string()),
        },
    );
    m.insert(
        "gemini-4-hydrogen".to_string(),
        ModelPrice {
            input_per_million: 1.50,
            cache_read_per_million: 0.075,
            cache_write_per_million: 1.875,
            output_per_million: 7.50,
            long_context_threshold: None,
            long_input_per_million: None,
            long_cache_read_per_million: None,
            long_output_per_million: None,
            note: Some("Google Gemini 4 Hydrogen paid tier (95% cache read discount)".to_string()),
        },
    );
    m.insert(
        "gemini-4-carbon".to_string(),
        ModelPrice {
            input_per_million: 4.00,
            cache_read_per_million: 0.20,
            cache_write_per_million: 5.00,
            output_per_million: 20.00,
            long_context_threshold: None,
            long_input_per_million: None,
            long_cache_read_per_million: None,
            long_output_per_million: None,
            note: Some("Google Gemini 4 Carbon paid tier (95% cache read discount)".to_string()),
        },
    );
    m.insert(
        "gemini-2.5-pro".to_string(),
        ModelPrice {
            input_per_million: 1.25,
            cache_read_per_million: 0.125,
            cache_write_per_million: 0.3125,
            output_per_million: 10.0,
            long_context_threshold: Some(200_000),
            long_input_per_million: Some(2.5),
            long_cache_read_per_million: Some(0.25),
            long_output_per_million: Some(15.0),
            note: Some("Google Gemini 2.5 Pro standard tier".to_string()),
        },
    );
    m.insert(
        "gemini-2.5-flash".to_string(),
        ModelPrice {
            input_per_million: 0.30,
            cache_read_per_million: 0.03,
            cache_write_per_million: 0.075,
            output_per_million: 2.50,
            long_context_threshold: None,
            long_input_per_million: None,
            long_cache_read_per_million: None,
            long_output_per_million: None,
            note: Some("Google Gemini 2.5 Flash standard tier".to_string()),
        },
    );
    m.insert(
        "claude-sonnet-5-5".to_string(),
        ModelPrice {
            input_per_million: 2.00,
            cache_read_per_million: 0.10,
            cache_write_per_million: 2.50,
            output_per_million: 10.00,
            long_context_threshold: None,
            long_input_per_million: None,
            long_cache_read_per_million: None,
            long_output_per_million: None,
            note: Some(
                "Anthropic Claude Sonnet 5.5 (0.05x cache read, 1.25x 5m write)".to_string(),
            ),
        },
    );
    m.insert(
        "claude-sonnet-4-6".to_string(),
        ModelPrice {
            input_per_million: 3.00,
            cache_read_per_million: 0.30,
            cache_write_per_million: 3.75,
            output_per_million: 15.00,
            long_context_threshold: Some(200_000),
            long_input_per_million: Some(6.00),
            long_cache_read_per_million: Some(0.60),
            long_output_per_million: Some(22.50),
            note: Some("Anthropic Claude Sonnet 4.6".to_string()),
        },
    );
    m.insert(
        "claude-opus-5-5".to_string(),
        ModelPrice {
            input_per_million: 4.00,
            cache_read_per_million: 0.20,
            cache_write_per_million: 5.00,
            output_per_million: 20.00,
            long_context_threshold: None,
            long_input_per_million: None,
            long_cache_read_per_million: None,
            long_output_per_million: None,
            note: Some("Anthropic Claude Opus 5.5 (0.05x cache read, 1.25x 5m write)".to_string()),
        },
    );
    m.insert(
        "claude-opus-4-6".to_string(),
        ModelPrice {
            input_per_million: 5.00,
            cache_read_per_million: 0.50,
            cache_write_per_million: 6.25,
            output_per_million: 25.00,
            long_context_threshold: None,
            long_input_per_million: None,
            long_cache_read_per_million: None,
            long_output_per_million: None,
            note: Some("Anthropic Claude Opus 4.6".to_string()),
        },
    );
    m
}

fn builtin_aliases() -> BTreeMap<String, String> {
    let mut a = BTreeMap::new();
    a.insert(
        "claude-sonnet-4-5".to_string(),
        "claude-sonnet-4-6".to_string(),
    );
    a.insert(
        "claude-3-7-sonnet".to_string(),
        "claude-sonnet-4-6".to_string(),
    );
    a.insert("claude-opus-4-5".to_string(), "claude-opus-4-6".to_string());
    a
}
