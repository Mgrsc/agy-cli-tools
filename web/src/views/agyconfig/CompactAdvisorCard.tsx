import { useState } from "react";
import { AlertTriangle, ChevronDown, ChevronRight, RefreshCw } from "lucide-react";
import { CompactAnalysis, CompactStrategyOption, fmtRelativeTs } from "../../api";
import { Badge, ghostBtn, inputCls } from "./shared";

const STRATEGY_META: Record<string, { label: string; shortLabel: string; desc: string }> = {
  quota_saver: {
    label: "省配额",
    shortLabel: "省配额",
    desc: "在帕累托前沿偏重降低 5h 配额总消耗，同时避免过度频繁压缩",
  },
  balanced: {
    label: "均衡（推荐）",
    shortLabel: "均衡",
    desc: "反事实仿真帕累托膝点，兼顾配额效率与长会话连贯性",
  },
  continuity: {
    label: "长连贯",
    shortLabel: "长连贯",
    desc: "优先减少长会话中途压缩打断，同时避开质量劣化区间",
  },
};

const QUALITY_REASON_LABELS: Record<string, string> = {
  hot_uncached_spike: "热缓存增量上升",
  cold_miss_spike: "异常冷未命中升高",
  hot_cache_drop: "热缓存命中下降",
  tool_error_spike: "工具错误率上升",
  req_error_spike: "请求错误率上升",
};

function fmtK(tokens: number): string {
  if (tokens <= 0) return "-";
  return `${Math.round(tokens / 1000)}K`;
}

function fmtWindow(tokens: number): string {
  if (tokens >= 1_000_000) return "1M";
  return fmtK(tokens);
}

function confidenceBadge(confidence: string): { label: string; tone: "green" | "amber" | "gray" } {
  if (confidence === "high") return { label: "高置信度", tone: "green" };
  if (confidence === "medium") return { label: "中置信度", tone: "amber" };
  return { label: "样本偏少", tone: "gray" };
}

function formatAutoTuneReason(reason: string | null, hysteresisTokens: number): string {
  if (!reason) return "尚未运行";
  if (reason === "disabled") return "未开启";
  if (reason === "manual_override") return "已暂停（因手动修改了阈值）";
  if (reason === "low_confidence") return "样本不足（需 ≥ 15 主会话），暂未自动改写";
  if (reason === "within_hysteresis") {
    return `当前值已在建议范围内（变化 < ${fmtK(hysteresisTokens)} 未改写）`;
  }
  if (reason.startsWith("auto_applied:")) {
    const parts = reason.split(":");
    return `已自动应用 ${parts[2] ?? ""}`;
  }
  if (reason.startsWith("applied:")) {
    const parts = reason.split(":");
    return `上次已应用 ${parts[2] ?? ""}`;
  }
  return reason;
}

function formatQuotaDelta(opt: CompactStrategyOption): string | null {
  if (opt.est_quota_delta_pct === null) return null;
  if (opt.id === "balanced" || Math.abs(opt.est_quota_delta_pct) < 0.05) {
    return "配额基准";
  }
  const sign = opt.est_quota_delta_pct > 0 ? "+" : "";
  return `配额 ${sign}${opt.est_quota_delta_pct.toFixed(1)}%`;
}

interface CompactAdvisorCardProps {
  analysis: CompactAnalysis | null;
  loading: boolean;
  busy: boolean;
  currentOverride: string | null;
  onRefresh: () => void;
  onApplyStrategy: (strategyId: string) => void;
  onUpdateAutoTune: (enabled: boolean, strategy?: string) => void;
}

export function CompactAdvisorCard({
  analysis,
  loading,
  busy,
  currentOverride,
  onRefresh,
  onApplyStrategy,
  onUpdateAutoTune,
}: CompactAdvisorCardProps) {
  const [showBuckets, setShowBuckets] = useState(false);

  if (!analysis) {
    return (
      <div className="mt-4 rounded-xl border border-gray-200 bg-gray-50/70 px-4 py-3 text-xs text-gray-500 dark:border-white/[0.08] dark:bg-white/[0.02] dark:text-gray-400">
        {loading ? "正在分析近 30 天上下文与配额数据..." : "暂未获取到历史统计数据"}
      </div>
    );
  }

  const conf = confidenceBadge(analysis.confidence);
  const auto = analysis.auto_tune;
  const activeStrategyMeta = STRATEGY_META[auto.strategy] ?? {
    label: auto.strategy,
    shortLabel: auto.strategy,
    desc: "",
  };
  const qualityReasonLabel = analysis.quality_knee_reason
    ? QUALITY_REASON_LABELS[analysis.quality_knee_reason] ?? analysis.quality_knee_reason
    : null;
  const hysteresisLabel = fmtK(analysis.hysteresis_tokens || 50_000);

  return (
    <div className="mt-4 space-y-3 rounded-xl border border-gray-200 bg-gray-50/70 p-4 dark:border-white/[0.08] dark:bg-white/[0.02]">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-center gap-2">
          <span className="text-xs font-semibold text-gray-900 dark:text-gray-100">
            近 {analysis.window_days} 天实测仿真分析
          </span>
          <Badge tone={conf.tone}>{conf.label}</Badge>
          <span className="text-[11px] text-gray-500 dark:text-gray-400">
            {analysis.total_sessions} 主会话
            {analysis.subagent_sessions_excluded > 0
              ? `（已排除 ${analysis.subagent_sessions_excluded} 子代理）`
              : ""}
            {" · "}
            {analysis.total_requests.toLocaleString()} 请求
            {analysis.primary_model ? ` · 主模型 ${analysis.primary_model}` : ""}
            {analysis.quota_pool ? ` · 池 ${analysis.quota_pool}` : ""}
          </span>
        </div>
        <button
          type="button"
          className={`${ghostBtn} !h-7 !px-2.5`}
          disabled={loading || busy}
          onClick={onRefresh}
        >
          <RefreshCw className={`h-3.5 w-3.5 ${loading ? "animate-spin" : ""}`} />
          重新分析
        </button>
      </div>

      {analysis.window_warning && (
        <div
          role="alert"
          className="flex items-start gap-2 rounded-lg border border-amber-400/40 bg-amber-50/90 px-3 py-2 text-[11px] leading-relaxed text-amber-900 dark:border-amber-500/30 dark:bg-amber-500/10 dark:text-amber-200"
        >
          <AlertTriangle className="mt-0.5 h-3.5 w-3.5 shrink-0 text-amber-600 dark:text-amber-400" />
          <div>
            检测到混用 {fmtWindow(analysis.window_warning.min_window_tokens)} 与{" "}
            {fmtWindow(analysis.window_warning.max_window_tokens)} 窗口模型（小窗口占比{" "}
            {analysis.window_warning.small_window_share_pct.toFixed(1)}%：
            {analysis.window_warning.small_window_models.join("、")}）。当前绝对值建议{" "}
            <span className="font-mono font-medium">{analysis.recommended_value}</span>{" "}
            超出小窗口安全上限，小窗口会话将被钳制到窗口尽头；若常切换小窗口模型，建议改用百分比（如{" "}
            <span className="font-mono font-medium">{analysis.window_warning.suggested_percent}</span>
            ）或手动下调。
          </div>
        </div>
      )}

      <div className="grid grid-cols-2 gap-2.5 text-xs md:grid-cols-4">
        <div className="rounded-lg border border-gray-200/80 bg-white px-3 py-2 dark:border-white/[0.06] dark:bg-white/[0.03]">
          <div className="text-[11px] text-gray-400">主会话需求 P50 / P75 / P90</div>
          <div className="mt-0.5 font-mono font-medium tabular-nums text-gray-900 dark:text-gray-100">
            {fmtK(analysis.peak_p50)} / {fmtK(analysis.peak_p75)} / {fmtK(analysis.peak_p90)}
          </div>
          {analysis.detected_compactions > 0 && (
            <div className="mt-0.5 text-[10px] text-gray-400">
              已还原 {analysis.detected_compactions} 次历史压缩
            </div>
          )}
        </div>
        <div className="rounded-lg border border-gray-200/80 bg-white px-3 py-2 dark:border-white/[0.06] dark:bg-white/[0.03]">
          <div className="text-[11px] text-gray-400">5h 配额加速拐点</div>
          <div className="mt-0.5 font-mono font-medium tabular-nums text-gray-900 dark:text-gray-100">
            {analysis.quota_knee_tokens ? `${fmtK(analysis.quota_knee_tokens)} 起` : "未检出"}
          </div>
          <div className="mt-0.5 text-[10px] text-gray-400">
            {analysis.quota_samples > 0 ? `${analysis.quota_samples} 段单调扣减样本` : "使用 Token 物理模型"}
          </div>
        </div>
        <div className="rounded-lg border border-gray-200/80 bg-white px-3 py-2 dark:border-white/[0.06] dark:bg-white/[0.03]">
          <div className="text-[11px] text-gray-400">去混杂质量劣化拐点</div>
          <div className="mt-0.5 font-mono font-medium tabular-nums text-gray-900 dark:text-gray-100">
            {analysis.quality_knee_tokens ? `${fmtK(analysis.quality_knee_tokens)} 起` : "未检出"}
          </div>
          {qualityReasonLabel && (
            <div className="mt-0.5 text-[10px] text-amber-600 dark:text-amber-400">
              {qualityReasonLabel}
            </div>
          )}
        </div>
        <div className="rounded-lg border border-gray-200/80 bg-white px-3 py-2 dark:border-white/[0.06] dark:bg-white/[0.03]">
          <div className="text-[11px] text-gray-400">
            当前生效 / 建议值（{activeStrategyMeta.shortLabel}）
          </div>
          <div className="mt-0.5 font-mono font-medium tabular-nums text-gray-900 dark:text-gray-100">
            {currentOverride ?? "服务端默认"} / {analysis.recommended_value}
          </div>
          <div className="mt-0.5 text-[10px] text-gray-400">
            窗口基线 {fmtWindow(analysis.effective_window_tokens)}
          </div>
        </div>
      </div>

      <div className="grid gap-2.5 md:grid-cols-3">
        {analysis.strategies.map((opt) => {
          const meta = STRATEGY_META[opt.id] ?? { label: opt.id, shortLabel: opt.id, desc: "" };
          const isCurrent =
            currentOverride !== null &&
            currentOverride.trim().toUpperCase() === opt.value.trim().toUpperCase();
          const isRecommended = opt.id === "balanced";
          const quotaDelta = formatQuotaDelta(opt);
          return (
            <div
              key={opt.id}
              className={`flex flex-col justify-between gap-2.5 rounded-lg border px-3 py-2.5 ${
                isRecommended
                  ? "border-zinc-400/70 bg-white dark:border-zinc-500/50 dark:bg-white/[0.04]"
                  : "border-gray-200/90 bg-white dark:border-white/[0.06] dark:bg-white/[0.02]"
              }`}
            >
              <div>
                <div className="flex items-center justify-between gap-2">
                  <span className="text-xs font-medium text-gray-900 dark:text-gray-100">
                    {meta.label}
                  </span>
                  <span className="font-mono text-sm font-semibold tabular-nums text-gray-900 dark:text-gray-100">
                    {opt.value}
                  </span>
                </div>
                <p className="mt-1 text-[11px] leading-relaxed text-gray-500 dark:text-gray-400">
                  {meta.desc}
                </p>
                {opt.est_compactions_30d !== null && (
                  <div className="mt-1.5 flex flex-wrap items-center gap-x-2 gap-y-0.5 font-mono text-[10px] tabular-nums text-gray-500 dark:text-gray-400">
                    <span>预计 {opt.est_compactions_30d} 次压缩</span>
                    {opt.est_affected_sessions_pct !== null && (
                      <span>({opt.est_affected_sessions_pct.toFixed(1)}% 会话)</span>
                    )}
                    {quotaDelta && <span>· {quotaDelta}</span>}
                  </div>
                )}
              </div>
              <div className="flex items-center justify-between gap-2">
                {isCurrent ? (
                  <Badge tone="green">当前已应用</Badge>
                ) : (
                  <span className="text-[11px] text-gray-400">
                    {auto.strategy === opt.id
                      ? auto.enabled
                        ? "自动微调策略"
                        : "当前所选策略"
                      : ""}
                  </span>
                )}
                <button
                  type="button"
                  className={`${ghostBtn} !h-7 !px-2.5`}
                  disabled={busy || isCurrent}
                  onClick={() => onApplyStrategy(opt.id)}
                >
                  应用 {opt.value}
                </button>
              </div>
            </div>
          );
        })}
      </div>

      <div className="flex flex-wrap items-center justify-between gap-3 border-t border-gray-200/80 pt-3 dark:border-white/[0.06]">
        <div className="min-w-0 space-y-0.5">
          <div className="flex items-center gap-2.5">
            <button
              type="button"
              role="switch"
              aria-checked={auto.enabled}
              aria-label="开启每日自动微调"
              disabled={busy}
              onClick={() => onUpdateAutoTune(!auto.enabled, auto.strategy)}
              className={`relative h-5 w-9 shrink-0 rounded-full transition disabled:opacity-50 ${
                auto.enabled ? "bg-emerald-500" : "bg-gray-300 dark:bg-white/20"
              }`}
            >
              <span
                className={`absolute top-0.5 h-4 w-4 rounded-full bg-white shadow transition-all ${
                  auto.enabled ? "left-[18px]" : "left-0.5"
                }`}
              />
            </button>
            <span className="text-xs font-medium text-gray-900 dark:text-gray-100">
              每日自动微调
            </span>
            <span className="text-[11px] text-gray-500 dark:text-gray-400">
              {formatAutoTuneReason(auto.last_reason, analysis.hysteresis_tokens || 50_000)}
              {auto.last_run_ts ? ` · ${fmtRelativeTs(auto.last_run_ts)}` : ""}
            </span>
          </div>
          <p className="text-[11px] text-gray-400">
            按所选策略每 24 小时评估一次，变化 ≥ {hysteresisLabel} 且样本充足时自动更新；手动保存阈值将自动暂停。
          </p>
        </div>

        <select
          aria-label="自动微调策略"
          className={`${inputCls} !h-8 w-40 text-xs`}
          disabled={busy}
          value={auto.strategy}
          onChange={(e) => onUpdateAutoTune(auto.enabled, e.target.value)}
        >
          {analysis.strategies.map((opt) => (
            <option key={opt.id} value={opt.id}>
              {STRATEGY_META[opt.id]?.shortLabel ?? opt.id}（{opt.value}）
            </option>
          ))}
        </select>
      </div>

      <div className="border-t border-gray-200/80 pt-2.5 dark:border-white/[0.06]">
        <button
          type="button"
          className="inline-flex items-center gap-1 text-[11px] font-medium text-gray-600 hover:text-gray-900 dark:text-gray-400 dark:hover:text-gray-200"
          onClick={() => setShowBuckets((v) => !v)}
        >
          {showBuckets ? <ChevronDown className="h-3.5 w-3.5" /> : <ChevronRight className="h-3.5 w-3.5" />}
          {showBuckets ? "收起各上下文区间实测明细" : "查看各上下文区间实测明细"}
        </button>

        {showBuckets && (
          <div className="mt-2 overflow-x-auto">
            <table className="w-full text-left text-[11px]">
              <thead>
                <tr className="border-b border-gray-200 text-gray-400 dark:border-white/[0.08]">
                  <th className="py-1.5 pr-3 font-medium">上下文区间</th>
                  <th className="py-1.5 px-2 text-right font-medium">主请求</th>
                  <th className="py-1.5 px-2 text-right font-medium">热缓存命中</th>
                  <th className="py-1.5 px-2 text-right font-medium">热缓存中位增量</th>
                  <th className="py-1.5 px-2 text-right font-medium">5h 中位扣减</th>
                  <th className="py-1.5 px-2 text-right font-medium">工具错误</th>
                  <th className="py-1.5 pl-2 text-right font-medium">请求错误</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-gray-100 font-mono tabular-nums dark:divide-white/[0.05]">
                {analysis.buckets.map((b) => {
                  const isQuotaKnee = analysis.quota_knee_tokens === b.lower_tokens;
                  const isQualityKnee = analysis.quality_knee_tokens === b.lower_tokens;
                  return (
                    <tr
                      key={b.label}
                      className={
                        isQuotaKnee || isQualityKnee
                          ? "bg-amber-50/70 dark:bg-amber-500/10"
                          : undefined
                      }
                    >
                      <td className="py-1.5 pr-3 text-gray-800 dark:text-gray-200">
                        <span className="inline-flex items-center gap-1.5">
                          {b.label}
                          {isQuotaKnee && <Badge tone="amber">配额拐点</Badge>}
                          {isQualityKnee && <Badge tone="blue">质量拐点</Badge>}
                        </span>
                      </td>
                      <td className="py-1.5 px-2 text-right text-gray-600 dark:text-gray-300">
                        {b.requests.toLocaleString()}
                      </td>
                      <td className="py-1.5 px-2 text-right text-gray-600 dark:text-gray-300">
                        {b.hot_requests > 0
                          ? `${b.hot_cache_hit_pct.toFixed(1)}%`
                          : b.requests > 0
                            ? `${b.cache_hit_pct.toFixed(1)}%`
                            : "-"}
                      </td>
                      <td className="py-1.5 px-2 text-right text-gray-600 dark:text-gray-300">
                        {b.hot_requests > 0 ? fmtK(b.median_hot_uncached_tokens) : "-"}
                      </td>
                      <td className="py-1.5 px-2 text-right text-gray-700 dark:text-gray-200">
                        {b.quota_pct_per_req !== null
                          ? `${b.quota_pct_per_req.toFixed(3)}%`
                          : "-"}
                      </td>
                      <td className="py-1.5 px-2 text-right text-gray-600 dark:text-gray-300">
                        {b.tool_calls > 0 ? `${b.tool_error_pct.toFixed(2)}%` : "-"}
                      </td>
                      <td className="py-1.5 pl-2 text-right text-gray-600 dark:text-gray-300">
                        {b.requests > 0 ? `${b.req_error_pct.toFixed(2)}%` : "-"}
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}
      </div>
    </div>
  );
}
