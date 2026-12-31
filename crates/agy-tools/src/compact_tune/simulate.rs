use super::quota::QuotaCostModel;
use super::{
    floor_to_step, format_compact_k, round1, CompactStrategyOption, CompactWindowWarning,
    DEFAULT_RECOMMENDED_TOKENS, MAX_RECOMMENDED_TOKENS, STRATEGY_BALANCED, STRATEGY_CONTINUITY,
    STRATEGY_QUOTA_SAVER, TOKEN_STEP,
};
use std::collections::HashMap;

const WINDOW_1M: u64 = 1_048_576;
const WINDOW_200K: u64 = 200_000;
const WINDOW_128K: u64 = 128_000;
const OBSERVED_1M_PROOF_TOKENS: u64 = 205_000;
const OBSERVED_200K_PROOF_TOKENS: u64 = 135_000;
const SMALL_WINDOW_THRESHOLD: u64 = 256_000;
const LARGE_WINDOW_THRESHOLD: u64 = 512_000;
const MIXED_WINDOW_MINORITY_SHARE: f64 = 0.05;
const SAFE_WINDOW_FRACTION: f64 = 0.80;

const SUMMARY_PROMPT_TOKENS: f64 = 2_000.0;
const SUMMARY_OUTPUT_TOKENS: f64 = 2_500.0;
const DEFAULT_POST_COMPACT_FLOOR: u64 = 25_000;
const DEFAULT_POST_COMPACT_REREAD_EXTRA: f64 = 4_200.0;
const MAX_POST_COMPACT_REREAD_EXTRA: f64 = 15_000.0;
const MIN_POST_COMPACT_FLOOR: u64 = 10_000;
const NORMAL_STEP_DELTA_FALLBACK: i64 = 3_000;

const WEIGHT_QUOTA_SAVER_Q: f64 = 0.75;
const WEIGHT_QUOTA_SAVER_C: f64 = 0.25;
const WEIGHT_BALANCED_Q: f64 = 0.50;
const WEIGHT_BALANCED_C: f64 = 0.50;
const WEIGHT_CONTINUITY_Q: f64 = 0.14;
const WEIGHT_CONTINUITY_C: f64 = 0.86;

#[derive(Clone, Debug)]
pub(crate) struct TrajectoryStep {
    pub is_init: bool,
    pub delta_or_init_ctx: i64,
    pub turn_input: u64,
    pub turn_output: u64,
    pub natural_cold: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct SessionTrajectory {
    pub recency_weight: f64,
    pub steps: Vec<TrajectoryStep>,
}

#[derive(Clone, Debug)]
pub(crate) struct WindowProfile {
    pub effective_window_tokens: u64,
    pub max_safe_tokens: u64,
    pub min_candidate_tokens: u64,
    pub hysteresis_tokens: u64,
    pub mixed_small_window: Option<MixedWindowInfo>,
}

#[derive(Clone, Debug)]
pub(crate) struct MixedWindowInfo {
    pub min_window_tokens: u64,
    pub max_window_tokens: u64,
    pub small_window_share_pct: f64,
    pub small_window_models: Vec<String>,
    pub small_safe_cap: u64,
}

#[derive(Clone, Debug)]
pub(crate) struct SimulationContext {
    pub post_compact_floor: u64,
    pub post_compact_reread_extra: f64,
    pub normal_step_delta: i64,
}

impl SimulationContext {
    pub(crate) fn from_observations(
        mut post_compact_floors: Vec<u64>,
        mut post_compact_uncached: Vec<u64>,
        mut normal_hot_uncached: Vec<u64>,
        mut normal_deltas: Vec<i64>,
        min_candidate: u64,
    ) -> Self {
        let floor_cap = (min_candidate / 2).max(15_000);
        let post_compact_floor = median_u64(&mut post_compact_floors)
            .unwrap_or(DEFAULT_POST_COMPACT_FLOOR)
            .clamp(MIN_POST_COMPACT_FLOOR, floor_cap);

        let post_compact_reread_extra = match (
            median_u64(&mut post_compact_uncached),
            median_u64(&mut normal_hot_uncached),
        ) {
            (Some(post), Some(norm)) if post > norm => {
                ((post - norm) as f64 * 3.0).min(MAX_POST_COMPACT_REREAD_EXTRA)
            }
            (Some(_), Some(_)) => 0.0,
            _ => DEFAULT_POST_COMPACT_REREAD_EXTRA,
        };

        normal_deltas.sort_unstable();
        let normal_step_delta = if normal_deltas.is_empty() {
            NORMAL_STEP_DELTA_FALLBACK
        } else {
            normal_deltas[normal_deltas.len() / 2].clamp(1_000, 15_000)
        };

        Self {
            post_compact_floor,
            post_compact_reread_extra,
            normal_step_delta,
        }
    }
}

fn median_u64(vals: &mut [u64]) -> Option<u64> {
    if vals.is_empty() {
        return None;
    }
    vals.sort_unstable();
    Some(vals[vals.len() / 2])
}

pub(crate) fn infer_model_context_window(model: &str, observed_max_ctx: u64) -> u64 {
    if observed_max_ctx > OBSERVED_1M_PROOF_TOKENS {
        return WINDOW_1M;
    }
    let lower = model.to_ascii_lowercase();
    if lower.contains("gemini") || lower.contains("1m") {
        return WINDOW_1M;
    }
    if lower.contains("claude") {
        if lower.contains("5-5") || lower.contains("5.5") {
            return WINDOW_1M;
        }
        return WINDOW_200K;
    }
    if lower.contains("gpt-4o") || lower.contains("gpt-4-turbo") {
        return if observed_max_ctx > OBSERVED_200K_PROOF_TOKENS {
            WINDOW_200K
        } else {
            WINDOW_128K
        };
    }
    if lower.contains("gpt")
        || lower.starts_with("o1")
        || lower.starts_with("o3")
        || lower.starts_with("o4")
    {
        return WINDOW_200K;
    }
    WINDOW_1M
}

pub(crate) fn analyze_window_profile(
    model_weights: &HashMap<String, f64>,
    model_max_ctx: &HashMap<String, u64>,
) -> WindowProfile {
    let mut total_w = 0.0;
    let mut small_w = 0.0;
    let mut large_w = 0.0;
    let mut min_small_window = u64::MAX;
    let mut max_window = 0u64;
    let mut small_models: Vec<(String, f64)> = Vec::new();

    for (model, &w) in model_weights {
        if w <= 0.0 || model.trim().is_empty() {
            continue;
        }
        let obs_max = model_max_ctx.get(model).copied().unwrap_or(0);
        let win = infer_model_context_window(model, obs_max);
        total_w += w;
        max_window = max_window.max(win);
        if win <= SMALL_WINDOW_THRESHOLD {
            small_w += w;
            min_small_window = min_small_window.min(win);
            small_models.push((model.clone(), w));
        } else if win >= LARGE_WINDOW_THRESHOLD {
            large_w += w;
        }
    }

    if total_w <= 0.0 {
        return WindowProfile {
            effective_window_tokens: WINDOW_1M,
            max_safe_tokens: MAX_RECOMMENDED_TOKENS,
            min_candidate_tokens: 150_000,
            hysteresis_tokens: 50_000,
            mixed_small_window: None,
        };
    }

    let small_share = small_w / total_w;
    let large_share = large_w / total_w;
    let effective_window_tokens = if small_share >= 0.50 && min_small_window < u64::MAX {
        min_small_window
    } else if max_window > 0 {
        max_window
    } else {
        WINDOW_1M
    };

    let max_safe_tokens = floor_to_step(
        (effective_window_tokens as f64 * SAFE_WINDOW_FRACTION) as u64,
        TOKEN_STEP,
    )
    .clamp(75_000, MAX_RECOMMENDED_TOKENS);

    let min_candidate_tokens = if max_safe_tokens <= 100_000 {
        50_000
    } else if max_safe_tokens <= 150_000 {
        75_000
    } else {
        150_000
    };

    let hysteresis_tokens = if effective_window_tokens <= SMALL_WINDOW_THRESHOLD {
        25_000
    } else {
        50_000
    };

    let mixed_small_window = if small_share >= MIXED_WINDOW_MINORITY_SHARE
        && large_share >= MIXED_WINDOW_MINORITY_SHARE
        && min_small_window < u64::MAX
        && max_window > min_small_window
    {
        small_models.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let small_safe_cap = floor_to_step(
            (min_small_window as f64 * SAFE_WINDOW_FRACTION) as u64,
            TOKEN_STEP,
        )
        .max(50_000);
        Some(MixedWindowInfo {
            min_window_tokens: min_small_window,
            max_window_tokens: max_window,
            small_window_share_pct: round1(small_share * 100.0),
            small_window_models: small_models.into_iter().take(3).map(|(m, _)| m).collect(),
            small_safe_cap,
        })
    } else {
        None
    };

    WindowProfile {
        effective_window_tokens,
        max_safe_tokens,
        min_candidate_tokens,
        hysteresis_tokens,
        mixed_small_window,
    }
}

pub(crate) fn build_window_warning(
    profile: &WindowProfile,
    recommended_tokens: u64,
) -> Option<CompactWindowWarning> {
    let info = profile.mixed_small_window.as_ref()?;
    if recommended_tokens <= info.small_safe_cap {
        return None;
    }
    let pct = ((info.small_safe_cap as f64 / info.min_window_tokens as f64) * 100.0)
        .round()
        .clamp(50.0, 80.0) as u64;
    Some(CompactWindowWarning {
        min_window_tokens: info.min_window_tokens,
        max_window_tokens: info.max_window_tokens,
        small_window_share_pct: info.small_window_share_pct,
        small_window_models: info.small_window_models.clone(),
        suggested_percent: format!("{pct}%"),
    })
}

#[derive(Clone, Debug)]
struct SimPoint {
    threshold: u64,
    weighted_quota: f64,
    weighted_compactions: f64,
    unweighted_compactions: u64,
    affected_sessions_pct: f64,
}

fn simulate_threshold(
    trajectories: &[SessionTrajectory],
    cost_model: &QuotaCostModel,
    sim_ctx: &SimulationContext,
    threshold: u64,
) -> SimPoint {
    let mut tot_q = 0.0;
    let mut tot_c = 0.0;
    let mut tot_w = 0.0;
    let mut affected_w = 0.0;
    let mut unweighted_c = 0u64;

    for traj in trajectories {
        tot_w += traj.recency_weight;
        let mut s_ctx = 0u64;
        let mut c_cnt = 0u64;
        let mut q_sum = 0.0;
        let mut just_compacted = false;

        for step in &traj.steps {
            if step.is_init {
                s_ctx = step.delta_or_init_ctx.max(0) as u64;
            } else {
                let next = (s_ctx as i64).saturating_add(step.delta_or_init_ctx);
                s_ctx = next.max(sim_ctx.post_compact_floor as i64) as u64;
            }

            if s_ctx >= threshold {
                q_sum += cost_model.turn_cost(
                    s_ctx,
                    SUMMARY_PROMPT_TOKENS,
                    s_ctx as f64,
                    SUMMARY_OUTPUT_TOKENS,
                );
                q_sum += cost_model.c_in_per_100k * (sim_ctx.post_compact_reread_extra / 100_000.0);
                s_ctx = sim_ctx.post_compact_floor;
                c_cnt += 1;
                just_compacted = true;
            }

            if just_compacted || step.natural_cold {
                q_sum += cost_model.turn_cost(s_ctx, s_ctx as f64, 0.0, step.turn_output as f64);
                just_compacted = false;
            } else {
                let unc = step.turn_input.min(s_ctx);
                let cr = s_ctx.saturating_sub(unc);
                q_sum += cost_model.turn_cost(s_ctx, unc as f64, cr as f64, step.turn_output as f64);
            }
        }

        tot_q += traj.recency_weight * q_sum;
        tot_c += traj.recency_weight * c_cnt as f64;
        unweighted_c += c_cnt;
        if c_cnt > 0 {
            affected_w += traj.recency_weight;
        }
    }

    let affected_sessions_pct = if tot_w > 0.0 {
        (affected_w / tot_w) * 100.0
    } else {
        0.0
    };

    SimPoint {
        threshold,
        weighted_quota: tot_q,
        weighted_compactions: tot_c,
        unweighted_compactions: unweighted_c,
        affected_sessions_pct,
    }
}

pub(crate) fn low_confidence_strategies(profile: &WindowProfile) -> Vec<CompactStrategyOption> {
    let (qs, bal, cont) = if profile.max_safe_tokens >= 300_000 {
        (200_000, DEFAULT_RECOMMENDED_TOKENS, 300_000)
    } else if profile.max_safe_tokens >= 150_000 {
        (100_000, 125_000, 150_000)
    } else {
        (50_000, 75_000, profile.max_safe_tokens.max(75_000))
    };

    vec![
        CompactStrategyOption {
            id: STRATEGY_QUOTA_SAVER.to_string(),
            value: format_compact_k(qs),
            tokens: qs,
            est_quota_delta_pct: None,
            est_compactions_30d: None,
            est_affected_sessions_pct: None,
        },
        CompactStrategyOption {
            id: STRATEGY_BALANCED.to_string(),
            value: format_compact_k(bal),
            tokens: bal,
            est_quota_delta_pct: None,
            est_compactions_30d: None,
            est_affected_sessions_pct: None,
        },
        CompactStrategyOption {
            id: STRATEGY_CONTINUITY.to_string(),
            value: format_compact_k(cont),
            tokens: cont,
            est_quota_delta_pct: None,
            est_compactions_30d: None,
            est_affected_sessions_pct: None,
        },
    ]
}

fn candidate_grid(profile: &WindowProfile) -> Vec<u64> {
    let mut cands = Vec::new();
    let mut t = profile.min_candidate_tokens;
    while t <= profile.max_safe_tokens {
        cands.push(t);
        t = t.saturating_add(TOKEN_STEP);
    }
    if cands.is_empty() {
        cands.push(profile.max_safe_tokens);
    }
    cands
}

fn non_dominated_indices(points: &[&SimPoint]) -> Vec<usize> {
    let mut keep = Vec::new();
    for (i, p) in points.iter().enumerate() {
        let dominated = points.iter().enumerate().any(|(j, other)| {
            if i == j {
                return false;
            }
            let le_q = other.weighted_quota <= p.weighted_quota + 1e-9;
            let le_c = other.weighted_compactions <= p.weighted_compactions + 1e-9;
            let lt_q = other.weighted_quota < p.weighted_quota - 1e-9;
            let lt_c = other.weighted_compactions < p.weighted_compactions - 1e-9;
            le_q && le_c && (lt_q || lt_c)
        });
        if !dominated {
            keep.push(i);
        }
    }
    if keep.is_empty() {
        (0..points.len()).collect()
    } else {
        keep
    }
}

pub(crate) fn select_pareto_strategies(
    trajectories: &[SessionTrajectory],
    cost_model: &QuotaCostModel,
    sim_ctx: &SimulationContext,
    profile: &WindowProfile,
    quality_knee: Option<u64>,
    confidence: &str,
) -> Vec<CompactStrategyOption> {
    if confidence == "low" || trajectories.is_empty() {
        return low_confidence_strategies(profile);
    }

    let cands = candidate_grid(profile);
    let all_pts: Vec<SimPoint> = cands
        .iter()
        .map(|&t| simulate_threshold(trajectories, cost_model, sim_ctx, t))
        .collect();

    let q_min = all_pts
        .iter()
        .map(|p| p.weighted_quota)
        .fold(f64::INFINITY, f64::min);
    let q_max = all_pts
        .iter()
        .map(|p| p.weighted_quota)
        .fold(f64::NEG_INFINITY, f64::max);
    let c_min = all_pts
        .iter()
        .map(|p| p.weighted_compactions)
        .fold(f64::INFINITY, f64::min);
    let c_max = all_pts
        .iter()
        .map(|p| p.weighted_compactions)
        .fold(f64::NEG_INFINITY, f64::max);

    let q_span = q_max - q_min;
    let c_span = c_max - c_min;

    let feasible: Vec<&SimPoint> = {
        let mut f: Vec<&SimPoint> = all_pts
            .iter()
            .filter(|p| quality_knee.is_none_or(|qk| p.threshold <= qk))
            .collect();
        if f.is_empty() {
            f.push(&all_pts[0]);
        }
        f
    };

    let (qs_pt, bal_pt, cont_pt) = if c_max <= 1e-9 {
        let base_t = feasible[0].threshold;
        let max_f = feasible.last().map(|p| p.threshold).unwrap_or(base_t);
        let qs_t = base_t;
        let bal_t = base_t;
        let cont_t = (base_t + TOKEN_STEP).min(max_f);
        let find_t = |target: u64| -> &SimPoint {
            feasible
                .iter()
                .copied()
                .find(|p| p.threshold == target)
                .unwrap_or(feasible[0])
        };
        (find_t(qs_t), find_t(bal_t), find_t(cont_t))
    } else {
        let frontier_idx = non_dominated_indices(&feasible);
        let pick = |wq: f64, wc: f64| -> &SimPoint {
            let mut best: Option<(f64, u64, &SimPoint)> = None;
            for &idx in &frontier_idx {
                let p = feasible[idx];
                let qn = if q_span > 1e-9 {
                    (p.weighted_quota - q_min) / q_span
                } else {
                    0.0
                };
                let cn = if c_span > 1e-9 {
                    (p.weighted_compactions - c_min) / c_span
                } else {
                    0.0
                };
                let dist = (wq * qn * qn + wc * cn * cn).sqrt();
                let replace = match best {
                    None => true,
                    Some((bd, bt, _)) => {
                        dist < bd - 1e-9 || ((dist - bd).abs() <= 1e-9 && p.threshold < bt)
                    }
                };
                if replace {
                    best = Some((dist, p.threshold, p));
                }
            }
            best.map(|(_, _, p)| p).unwrap_or(feasible[0])
        };

        let qs_raw = pick(WEIGHT_QUOTA_SAVER_Q, WEIGHT_QUOTA_SAVER_C);
        let bal_raw = pick(WEIGHT_BALANCED_Q, WEIGHT_BALANCED_C);
        let cont_raw = pick(WEIGHT_CONTINUITY_Q, WEIGHT_CONTINUITY_C);

        let qs_t = qs_raw.threshold;
        let bal_t = bal_raw.threshold.max(qs_t);
        let cont_t = cont_raw.threshold.max(bal_t);
        let lookup = |target: u64| -> &SimPoint {
            feasible
                .iter()
                .copied()
                .find(|p| p.threshold == target)
                .unwrap_or(qs_raw)
        };
        (lookup(qs_t), lookup(bal_t), lookup(cont_t))
    };

    let bal_q = bal_pt.weighted_quota;
    let make_opt = |id: &str, p: &SimPoint| -> CompactStrategyOption {
        let delta_pct = if bal_q > 1e-9 {
            Some(round1(((p.weighted_quota - bal_q) / bal_q) * 100.0))
        } else {
            Some(0.0)
        };
        CompactStrategyOption {
            id: id.to_string(),
            value: format_compact_k(p.threshold),
            tokens: p.threshold,
            est_quota_delta_pct: delta_pct,
            est_compactions_30d: Some(p.unweighted_compactions),
            est_affected_sessions_pct: Some(round1(p.affected_sessions_pct)),
        }
    };

    vec![
        make_opt(STRATEGY_QUOTA_SAVER, qs_pt),
        make_opt(STRATEGY_BALANCED, bal_pt),
        make_opt(STRATEGY_CONTINUITY, cont_pt),
    ]
}
