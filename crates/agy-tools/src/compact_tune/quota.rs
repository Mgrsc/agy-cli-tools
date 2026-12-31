use super::{bucket_index, round4, ContextBucketStat, BUCKET_SPECS};
use chrono::DateTime;
use std::collections::HashMap;

pub(crate) const MIN_BUCKET_REQS_FOR_QUOTA: u64 = 15;
pub(crate) const MIN_BUCKET_WINDOWS_FOR_QUOTA: u64 = 4;
const QUOTA_KNEE_MULTIPLIER: f64 = 1.50;
const MIN_INTERVALS_FOR_REGRESSION: usize = 20;
const MAX_QUOTA_DROP_SPAN_SECS: i64 = 1_800;
const MAX_SINGLE_QUOTA_DROP_FRAC: f64 = 0.20;
const IDLE_GAP_ANCHOR_RESET_SECS: i64 = 900;
const RESET_TIME_EPOCH_STEP_SECS: i64 = 600;
const FALLBACK_RESET_IDLE_SECS: i64 = 1_800;
const RESET_FRAC_EPSILON: f64 = 0.005;
const STALE_FRAC_EPSILON: f64 = 1e-6;
const HUBER_DELTA: f64 = 0.12;
const HUBER_ITERS: usize = 35;
const HUBER_RIDGE: f64 = 1e-3;
const MIN_UNCACHED_TO_CACHE_RATIO: f64 = 5.0;
const MULT_SHRINKAGE_PRIOR_WINDOWS: f64 = 5.0;
const MIN_BUCKET_MULT: f64 = 0.85;
const MAX_BUCKET_MULT: f64 = 3.0;

const DEFAULT_COST_BASE: f64 = 0.02;
const DEFAULT_COST_INPUT_PER_100K: f64 = 1.00;
const DEFAULT_COST_CACHE_PER_100K: f64 = 0.08;
const DEFAULT_COST_OUTPUT_PER_10K: f64 = 0.20;

pub(crate) struct PoolRequest {
    pub created_ts: i64,
    pub input_tokens: u64,
    pub cache_read_tokens: u64,
    pub output_tokens: u64,
}

pub(crate) struct TelemetryQuotaRow {
    pub account_email: String,
    pub ts: i64,
    pub remaining_fraction: f64,
    pub reset_time: String,
}

#[derive(Clone, Debug)]
pub(crate) struct DrainInterval {
    pub weight: f64,
    pub drop_pct: f64,
    pub req_count: u64,
    pub sum_input: u128,
    pub sum_cache_read: u128,
    pub sum_output: u128,
    pub avg_ctx: u64,
}

#[derive(Clone, Debug)]
pub(crate) struct BucketQuotaAgg {
    pub windows: u64,
    pub reqs: u64,
    pub robust_pct_per_req: Option<f64>,
}

#[derive(Clone, Debug)]
pub(crate) struct QuotaCostModel {
    pub c_base: f64,
    pub c_in_per_100k: f64,
    pub c_cr_per_100k: f64,
    pub c_out_per_10k: f64,
    pub bucket_mult: Vec<f64>,
    pub calibrated_from_telemetry: bool,
}

impl QuotaCostModel {
    pub(crate) fn fallback_physics() -> Self {
        Self {
            c_base: DEFAULT_COST_BASE,
            c_in_per_100k: DEFAULT_COST_INPUT_PER_100K,
            c_cr_per_100k: DEFAULT_COST_CACHE_PER_100K,
            c_out_per_10k: DEFAULT_COST_OUTPUT_PER_10K,
            bucket_mult: vec![1.0; BUCKET_SPECS.len()],
            calibrated_from_telemetry: false,
        }
    }

    pub(crate) fn linear_turn_cost(&self, input_tokens: f64, cache_read_tokens: f64, output_tokens: f64) -> f64 {
        self.c_base
            + self.c_in_per_100k * (input_tokens / 100_000.0)
            + self.c_cr_per_100k * (cache_read_tokens / 100_000.0)
            + self.c_out_per_10k * (output_tokens / 10_000.0)
    }

    pub(crate) fn turn_cost(&self, ctx_tokens: u64, input_tokens: f64, cache_read_tokens: f64, output_tokens: f64) -> f64 {
        let idx = bucket_index(ctx_tokens).min(self.bucket_mult.len().saturating_sub(1));
        let mult = self.bucket_mult.get(idx).copied().unwrap_or(1.0);
        self.linear_turn_cost(input_tokens, cache_read_tokens, output_tokens) * mult
    }
}

pub(crate) fn is_3p_model(model: &str) -> bool {
    let lower = model.to_ascii_lowercase();
    ["claude", "gpt", "sonnet", "opus", "haiku", "3p"]
        .iter()
        .any(|k| lower.contains(k))
        || lower.starts_with("o1")
        || lower.starts_with("o3")
        || lower.starts_with("o4")
}

pub(crate) fn quota_pool_for_model(model: &str) -> &'static str {
    if is_3p_model(model) {
        "3p-5h"
    } else {
        "gemini-5h"
    }
}

pub(crate) fn recency_weight(now_ts: i64, event_ts: i64, half_life_days: f64) -> f64 {
    let age_secs = (now_ts - event_ts).max(0) as f64;
    let age_days = age_secs / 86_400.0;
    2.0_f64.powf(-age_days / half_life_days)
}

pub(crate) fn weighted_median(items: &mut Vec<(f64, f64)>) -> Option<f64> {
    items.retain(|(v, w)| v.is_finite() && w.is_finite() && *w > 0.0);
    if items.is_empty() {
        return None;
    }
    items.sort_by(|a, b| a.0.total_cmp(&b.0));
    let total_w: f64 = items.iter().map(|(_, w)| *w).sum();
    if total_w <= 0.0 {
        return None;
    }
    let half = total_w * 0.5;
    let mut acc = 0.0;
    for &(val, w) in items.iter() {
        acc += w;
        if acc >= half {
            return Some(val);
        }
    }
    items.last().map(|(v, _)| *v)
}

fn parse_rfc3339_ts(raw: &str) -> Option<i64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    DateTime::parse_from_rfc3339(trimmed)
        .ok()
        .map(|dt| dt.timestamp())
}

pub(crate) fn extract_lower_envelope_intervals(
    snapshots: &[TelemetryQuotaRow],
    reqs_by_account: &HashMap<String, Vec<PoolRequest>>,
    unattributed_req_ts: &[i64],
    now_ts: i64,
    half_life_days: f64,
) -> Vec<DrainInterval> {
    let mut by_account: HashMap<&str, Vec<&TelemetryQuotaRow>> = HashMap::new();
    for row in snapshots {
        if row.account_email.is_empty() || !row.remaining_fraction.is_finite() {
            continue;
        }
        by_account
            .entry(row.account_email.as_str())
            .or_default()
            .push(row);
    }

    let mut intervals = Vec::new();
    for (account, mut seq) in by_account {
        let Some(acc_reqs) = reqs_by_account.get(account) else {
            continue;
        };
        if acc_reqs.is_empty() || seq.len() < 2 {
            continue;
        }
        seq.sort_by_key(|r| r.ts);

        let mut min_frac = seq[0].remaining_fraction;
        let mut anchor_ts = seq[0].ts;
        let mut cur_reset_ts = parse_rfc3339_ts(&seq[0].reset_time);
        let mut last_ts = seq[0].ts;

        for row in &seq[1..] {
            let ts = row.ts;
            let frac = row.remaining_fraction;
            let rt = parse_rfc3339_ts(&row.reset_time);

            if let (Some(new_rt), Some(prev_rt)) = (rt, cur_reset_ts) {
                if prev_rt - new_rt >= RESET_TIME_EPOCH_STEP_SECS {
                    continue;
                }
            }

            let epoch_advanced = match (rt, cur_reset_ts) {
                (Some(new_rt), Some(prev_rt)) => new_rt - prev_rt >= RESET_TIME_EPOCH_STEP_SECS,
                _ => false,
            };
            let fallback_reset =
                (rt.is_none() || cur_reset_ts.is_none()) && (ts - last_ts > FALLBACK_RESET_IDLE_SECS);
            if (epoch_advanced || fallback_reset) && frac > min_frac + RESET_FRAC_EPSILON {
                min_frac = frac;
                anchor_ts = ts;
                if rt.is_some() {
                    cur_reset_ts = rt;
                }
                last_ts = ts;
                continue;
            }

            if let Some(new_rt) = rt {
                if cur_reset_ts.is_none_or(|prev_rt| new_rt > prev_rt) {
                    cur_reset_ts = Some(new_rt);
                }
            }

            if frac > min_frac + STALE_FRAC_EPSILON {
                last_ts = ts;
                continue;
            }

            if ts - last_ts > IDLE_GAP_ANCHOR_RESET_SECS {
                anchor_ts = ts;
                min_frac = frac;
                last_ts = ts;
                continue;
            }

            let drop = min_frac - frac;
            if drop > STALE_FRAC_EPSILON {
                let span = ts - anchor_ts;
                if (1..=MAX_QUOTA_DROP_SPAN_SECS).contains(&span) && drop < MAX_SINGLE_QUOTA_DROP_FRAC
                {
                    let lo = acc_reqs.partition_point(|r| r.created_ts <= anchor_ts);
                    let hi = acc_reqs.partition_point(|r| r.created_ts <= ts);
                    let u_lo = unattributed_req_ts.partition_point(|&t| t <= anchor_ts);
                    let u_hi = unattributed_req_ts.partition_point(|&t| t <= ts);

                    if hi > lo && u_lo == u_hi {
                        let slice = &acc_reqs[lo..hi];
                        let req_count = slice.len() as u64;
                        let sum_input: u128 = slice.iter().map(|r| r.input_tokens as u128).sum();
                        let sum_cache_read: u128 =
                            slice.iter().map(|r| r.cache_read_tokens as u128).sum();
                        let sum_output: u128 = slice.iter().map(|r| r.output_tokens as u128).sum();
                        let avg_ctx = ((sum_input + sum_cache_read) / req_count as u128) as u64;

                        intervals.push(DrainInterval {
                            weight: recency_weight(now_ts, ts, half_life_days),
                            drop_pct: drop * 100.0,
                            req_count,
                            sum_input,
                            sum_cache_read,
                            sum_output,
                            avg_ctx,
                        });
                    }
                }
                min_frac = frac;
                anchor_ts = ts;
            }
            last_ts = ts;
        }
    }

    intervals
}

pub(crate) fn aggregate_bucket_quotas(intervals: &[DrainInterval]) -> Vec<BucketQuotaAgg> {
    let mut rates_by_bucket: Vec<Vec<(f64, f64)>> = vec![Vec::new(); BUCKET_SPECS.len()];
    let mut windows = vec![0u64; BUCKET_SPECS.len()];
    let mut reqs = vec![0u64; BUCKET_SPECS.len()];

    for iv in intervals {
        let idx = bucket_index(iv.avg_ctx);
        windows[idx] += 1;
        reqs[idx] += iv.req_count;
        let rate = iv.drop_pct / iv.req_count as f64;
        rates_by_bucket[idx].push((rate, iv.weight * iv.req_count as f64));
    }

    (0..BUCKET_SPECS.len())
        .map(|idx| {
            let robust_pct_per_req = if reqs[idx] >= MIN_BUCKET_REQS_FOR_QUOTA
                && windows[idx] >= MIN_BUCKET_WINDOWS_FOR_QUOTA
            {
                weighted_median(&mut rates_by_bucket[idx]).map(round4)
            } else {
                None
            };
            BucketQuotaAgg {
                windows: windows[idx],
                reqs: reqs[idx],
                robust_pct_per_req,
            }
        })
        .collect()
}

pub(crate) fn detect_quota_knee(buckets: &[ContextBucketStat]) -> Option<u64> {
    let (baseline, min_scan_lower) = quota_baseline(buckets)?;
    if baseline <= 0.0 {
        return None;
    }

    for b in buckets.iter().filter(|b| b.lower_tokens >= min_scan_lower) {
        if b.quota_reqs >= MIN_BUCKET_REQS_FOR_QUOTA
            && b.quota_windows >= MIN_BUCKET_WINDOWS_FOR_QUOTA
        {
            if let Some(rate) = b.quota_pct_per_req {
                if rate >= baseline * QUOTA_KNEE_MULTIPLIER {
                    return Some(b.lower_tokens);
                }
            }
        }
    }
    None
}

fn quota_baseline(buckets: &[ContextBucketStat]) -> Option<(f64, u64)> {
    if let Some(b100) = buckets.iter().find(|b| b.lower_tokens == 100_000) {
        if b100.quota_reqs >= MIN_BUCKET_REQS_FOR_QUOTA
            && b100.quota_windows >= MIN_BUCKET_WINDOWS_FOR_QUOTA
        {
            if let Some(rate) = b100.quota_pct_per_req {
                if rate > 0.0 {
                    return Some((rate, 150_000));
                }
            }
        }
    }

    let mut sum_w = 0.0;
    let mut sum_reqs = 0u64;
    let mut sum_wins = 0u64;
    for b in buckets.iter().filter(|b| b.lower_tokens < 150_000) {
        if let Some(rate) = b.quota_pct_per_req {
            sum_w += rate * b.quota_reqs as f64;
            sum_reqs += b.quota_reqs;
            sum_wins += b.quota_windows;
        }
    }
    if sum_reqs >= MIN_BUCKET_REQS_FOR_QUOTA && sum_wins >= MIN_BUCKET_WINDOWS_FOR_QUOTA && sum_w > 0.0 {
        return Some((sum_w / sum_reqs as f64, 150_000));
    }

    if let Some(b150) = buckets.iter().find(|b| b.lower_tokens == 150_000) {
        if b150.quota_reqs >= MIN_BUCKET_REQS_FOR_QUOTA
            && b150.quota_windows >= MIN_BUCKET_WINDOWS_FOR_QUOTA
        {
            if let Some(rate) = b150.quota_pct_per_req {
                if rate > 0.0 {
                    return Some((rate, 200_000));
                }
            }
        }
    }
    None
}

fn solve_4x4(mut a: [[f64; 4]; 4], mut b: [f64; 4]) -> Option<[f64; 4]> {
    for i in 0..4 {
        let mut piv = i;
        let mut max_val = a[i][i].abs();
        for (r, row) in a.iter().enumerate().skip(i + 1) {
            let v = row[i].abs();
            if v > max_val {
                max_val = v;
                piv = r;
            }
        }
        if max_val < 1e-12 {
            return None;
        }
        if piv != i {
            a.swap(i, piv);
            b.swap(i, piv);
        }
        for r in (i + 1)..4 {
            let factor = a[r][i] / a[i][i];
            for c in i..4 {
                a[r][c] -= factor * a[i][c];
            }
            b[r] -= factor * b[i];
        }
    }
    let mut x = [0.0; 4];
    for i in (0..4).rev() {
        let mut sum = b[i];
        for c in (i + 1)..4 {
            sum -= a[i][c] * x[c];
        }
        x[i] = sum / a[i][i];
        if !x[i].is_finite() {
            return None;
        }
    }
    Some(x)
}

pub(crate) fn fit_quota_cost_model(intervals: &[DrainInterval]) -> QuotaCostModel {
    if intervals.len() < MIN_INTERVALS_FOR_REGRESSION {
        return QuotaCostModel::fallback_physics();
    }

    let mut params = [0.03, 0.80, 0.06, 0.12];
    for _ in 0..HUBER_ITERS {
        let mut a = [[0.0; 4]; 4];
        for (i, row) in a.iter_mut().enumerate() {
            row[i] = HUBER_RIDGE;
        }
        let mut rhs = [0.0; 4];

        for iv in intervals {
            let cnt = iv.req_count as f64;
            let y = iv.drop_pct / cnt;
            let xs = [
                1.0,
                (iv.sum_input as f64 / cnt) / 100_000.0,
                (iv.sum_cache_read as f64 / cnt) / 100_000.0,
                (iv.sum_output as f64 / cnt) / 10_000.0,
            ];
            let pred = params[0] * xs[0]
                + params[1] * xs[1]
                + params[2] * xs[2]
                + params[3] * xs[3];
            let resid = (y - pred).abs();
            let huber = if resid <= HUBER_DELTA {
                1.0
            } else {
                HUBER_DELTA / resid
            };
            let w = iv.weight * cnt * huber;
            for i in 0..4 {
                rhs[i] += w * xs[i] * y;
                for j in 0..4 {
                    a[i][j] += w * xs[i] * xs[j];
                }
            }
        }

        if let Some(sol) = solve_4x4(a, rhs) {
            for i in 0..4 {
                params[i] = sol[i].max(0.0);
            }
        } else {
            return QuotaCostModel::fallback_physics();
        }
    }

    if params[1] + params[2] + params[3] < 1e-5 {
        return QuotaCostModel::fallback_physics();
    }

    let c_base = params[0];
    let c_cr = params[2].max(params[1] * 0.02);
    let c_in = params[1].max(c_cr * MIN_UNCACHED_TO_CACHE_RATIO);
    let c_out = params[3].max(c_cr * 0.5);

    let mut model = QuotaCostModel {
        c_base,
        c_in_per_100k: c_in,
        c_cr_per_100k: c_cr,
        c_out_per_10k: c_out,
        bucket_mult: vec![1.0; BUCKET_SPECS.len()],
        calibrated_from_telemetry: true,
    };

    let mut ratios_by_bucket: Vec<Vec<(f64, f64)>> = vec![Vec::new(); BUCKET_SPECS.len()];
    let mut wins_by_bucket = vec![0u64; BUCKET_SPECS.len()];
    let mut reqs_by_bucket = vec![0u64; BUCKET_SPECS.len()];
    for iv in intervals {
        let cnt = iv.req_count as f64;
        let avg_in = iv.sum_input as f64 / cnt;
        let avg_cr = iv.sum_cache_read as f64 / cnt;
        let avg_out = iv.sum_output as f64 / cnt;
        let pred_per_req = model.linear_turn_cost(avg_in, avg_cr, avg_out);
        if pred_per_req > 1e-6 {
            let idx = bucket_index(iv.avg_ctx);
            let ratio = (iv.drop_pct / cnt) / pred_per_req;
            ratios_by_bucket[idx].push((ratio, iv.weight * cnt));
            wins_by_bucket[idx] += 1;
            reqs_by_bucket[idx] += iv.req_count;
        }
    }

    let mut mults = vec![1.0; BUCKET_SPECS.len()];
    let mut observed = vec![false; BUCKET_SPECS.len()];
    for idx in 0..BUCKET_SPECS.len() {
        if reqs_by_bucket[idx] >= MIN_BUCKET_REQS_FOR_QUOTA
            && wins_by_bucket[idx] >= MIN_BUCKET_WINDOWS_FOR_QUOTA
        {
            if let Some(med_ratio) = weighted_median(&mut ratios_by_bucket[idx]) {
                let n = wins_by_bucket[idx] as f64;
                let shrunk = (n * med_ratio + MULT_SHRINKAGE_PRIOR_WINDOWS)
                    / (n + MULT_SHRINKAGE_PRIOR_WINDOWS);
                mults[idx] = shrunk.clamp(MIN_BUCKET_MULT, MAX_BUCKET_MULT);
                observed[idx] = true;
            }
        }
    }

    let mut running_mult = 1.0_f64;
    for idx in 0..BUCKET_SPECS.len() {
        if BUCKET_SPECS[idx].lower < 150_000 {
            if observed[idx] {
                running_mult = mults[idx];
            }
            continue;
        }
        if observed[idx] {
            if mults[idx] < running_mult {
                mults[idx] = running_mult;
            } else {
                running_mult = mults[idx];
            }
        } else {
            mults[idx] = running_mult;
        }
    }

    model.bucket_mult = mults;
    model
}
