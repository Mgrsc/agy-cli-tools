import { useEffect, useMemo, useState } from "react";
import { ArrowRight, ArrowRightLeft, Image as ImageIcon, RefreshCw } from "lucide-react";
import {
  AccountRow,
  ModelRow,
  ProjectRow,
  SummaryStats,
  TimeSeriesPoint,
  VaultAccount,
  VaultOverviewResponse,
  api,
  fmtTokens,
  fmtUsd,
} from "../api";
import { DeltaBadge } from "../components/DeltaBadge";
import { EChart } from "../components/EChart";
import { VariantBadge } from "../components/VariantBadge";
import {
  ImageQuotaRows,
  PoolQuotaRows,
  compactPoolLabel,
  effectiveGroupPct,
  formatQuotaPct,
  quotaTone,
  tierBadgeClass,
} from "../components/quota/QuotaWidgets";

interface OverviewViewProps {
  summary: SummaryStats | null;
  prevSummary: SummaryStats | null;
  timeseries: TimeSeriesPoint[];
  models: ModelRow[];
  projects: ProjectRow[];
  accounts: AccountRow[];
  vault: VaultOverviewResponse | null;
  onRefreshVault: () => Promise<void>;
  onOpenAccounts: () => void;
  granularity: "day" | "hour";
  onGranularityChange: (g: "day" | "hour") => void;
  dark: boolean;
  loading: boolean;
}

const PROJECT_RANK_LIMIT = 7;

export function OverviewView({
  summary,
  timeseries,
  models,
  projects,
  accounts,
  vault,
  onRefreshVault,
  onOpenAccounts,
  granularity,
  onGranularityChange,
  dark,
  loading,
  prevSummary,
}: OverviewViewProps) {
  const [metric, setMetric] = useState<"tokens" | "cost" | "requests">("tokens");
  const [refreshingQuota, setRefreshingQuota] = useState(false);
  const [switchingId, setSwitchingId] = useState<string | null>(null);
  const [nowMs, setNowMs] = useState(() => Date.now());

  useEffect(() => {
    const id = window.setInterval(() => setNowMs(Date.now()), 30_000);
    return () => window.clearInterval(id);
  }, []);

  const axisColor = dark ? "#9ca3af" : "#6b685f";
  const splitLine = dark ? "rgba(255,255,255,0.07)" : "rgba(34,33,30,0.08)";
  const tooltipBg = dark ? "#1e222b" : "#f8f7f3";
  const tooltipBorder = dark ? "rgba(255,255,255,0.12)" : "#d4d2c9";
  const tooltipText = dark ? "#f3f4f6" : "#22211e";

  const trendOption = useMemo(() => {
    const labels = timeseries.map((p) => p.bucket);
    const common = {
      tooltip: {
        trigger: "axis",
        backgroundColor: tooltipBg,
        borderColor: tooltipBorder,
        borderWidth: 1,
        textStyle: { color: tooltipText, fontSize: 12 },
        extraCssText: "border-radius: 10px; box-shadow: 0 8px 24px rgba(0,0,0,0.12);",
      },
      grid: { left: 50, right: 16, top: 36, bottom: 28, containLabel: true },
      xAxis: {
        type: "category",
        data: labels,
        axisLine: { lineStyle: { color: splitLine } },
        axisTick: { show: false },
        axisLabel: { color: axisColor, fontSize: 12 },
      },
      yAxis: {
        type: "value",
        splitLine: { lineStyle: { color: splitLine, type: "dashed" } },
        axisLabel: {
          color: axisColor,
          fontSize: 12,
          formatter: (val: number) =>
            metric === "cost"
              ? `$${val.toFixed(2)}`
              : metric === "tokens"
              ? fmtTokens(val)
              : String(val),
        },
      },
    };

    if (metric === "tokens") {
      return {
        ...common,
        legend: {
          top: 0,
          right: 0,
          textStyle: { color: axisColor, fontSize: 12 },
          itemWidth: 10,
          itemHeight: 10,
          icon: "roundRect",
        },
        series: [
          {
            name: "缓存命中",
            type: "bar",
            stack: "tok",
            barMaxWidth: 24,
            itemStyle: { color: "#10b981" },
            data: timeseries.map((p) => p.cache_read_tokens),
          },
          {
            name: "新增输入",
            type: "bar",
            stack: "tok",
            barMaxWidth: 24,
            itemStyle: { color: "#2563eb" },
            data: timeseries.map((p) => p.input_tokens),
          },
          {
            name: "输出 Token",
            type: "bar",
            stack: "tok",
            barMaxWidth: 24,
            itemStyle: { color: "#f59e0b", borderRadius: [4, 4, 0, 0] },
            data: timeseries.map((p) => p.output_tokens),
          },
        ],
      };
    }

    if (metric === "cost") {
      return {
        ...common,
        series: [
          {
            name: "估算费用 (USD)",
            type: "line",
            smooth: 0.3,
            symbol: "circle",
            symbolSize: 6,
            lineStyle: { width: 2.5, color: "#2563eb" },
            itemStyle: { color: "#2563eb" },
            areaStyle: {
              color: {
                type: "linear",
                x: 0,
                y: 0,
                x2: 0,
                y2: 1,
                colorStops: [
                  { offset: 0, color: "rgba(37,99,235,0.22)" },
                  { offset: 1, color: "rgba(37,99,235,0.01)" },
                ],
              },
            },
            data: timeseries.map((p) => Number(p.estimated_cost_usd.toFixed(4))),
          },
        ],
      };
    }

    return {
      ...common,
      series: [
        {
          name: "请求次数",
          type: "bar",
          barMaxWidth: 26,
          itemStyle: { color: "#2563eb", borderRadius: [4, 4, 0, 0] },
          data: timeseries.map((p) => p.requests),
        },
      ],
    };
  }, [timeseries, metric, axisColor, splitLine, tooltipBg, tooltipBorder, tooltipText]);

  const totalTok = summary?.total_tokens ?? 0;
  const inPct = totalTok > 0 ? ((summary?.input_tokens ?? 0) / totalTok) * 100 : 0;
  const crPct = totalTok > 0 ? ((summary?.cache_read_tokens ?? 0) / totalTok) * 100 : 0;
  const outPct = totalTok > 0 ? ((summary?.output_tokens ?? 0) / totalTok) * 100 : 0;

  const vaultAccounts = vault?.accounts ?? [];
  const activeAccount: VaultAccount | undefined =
    vaultAccounts.find((a) => a.is_active) ?? vaultAccounts[0];
  const otherAccounts = vaultAccounts.filter((a) => a.id !== activeAccount?.id);

  const handleQuickRefresh = async () => {
    setRefreshingQuota(true);
    try {
      await api.vaultRefresh(activeAccount?.id);
      await onRefreshVault();
    } finally {
      setRefreshingQuota(false);
    }
  };

  const handleQuickSwitch = async (acc: VaultAccount) => {
    setSwitchingId(acc.id);
    try {
      await api.vaultSwitch(acc.id);
      await onRefreshVault();
    } finally {
      setSwitchingId(null);
    }
  };

  const maxProjectTokens = Math.max(1, ...projects.map((p) => p.total_tokens));
  const maxModelTokens = Math.max(1, ...models.map((m) => m.total_tokens));

  return (
    <div className="space-y-6">
      {!loading && summary && summary.total_requests === 0 && (
        <div className="card px-5 py-4 text-sm text-gray-600 dark:text-gray-300">
          当前筛选条件下没有请求记录。可以放宽时间范围或重置筛选；如果从未同步过，请点击侧边栏的“同步日志”。
        </div>
      )}
      <div className="grid grid-cols-1 gap-5 sm:grid-cols-2 xl:grid-cols-4">
        <div className="card p-5">
          <div className="flex items-center justify-between text-xs font-medium text-gray-500 dark:text-gray-400">
            <span>估算总费用</span>
            <span className="rounded-md bg-gray-100 px-2 py-0.5 font-mono text-xs text-gray-600 dark:bg-white/[0.07] dark:text-gray-300">
              覆盖 {(summary?.priced_coverage_pct ?? 0).toFixed(0)}%
            </span>
          </div>
          <div className="mt-3 font-mono text-3xl font-bold tracking-tight tabular-nums">
            {loading && !summary ? "—" : fmtUsd(summary?.estimated_cost_usd ?? 0)}
          </div>
          <div className="mt-1">
            <DeltaBadge
              current={summary?.estimated_cost_usd ?? 0}
              previous={prevSummary?.estimated_cost_usd}
              upIsBad
            />
          </div>
          <div className="mt-3 flex flex-wrap gap-x-3 gap-y-1 font-mono text-xs text-gray-500 tabular-nums dark:text-gray-400">
            <span>输入 {fmtUsd(summary?.input_cost_usd ?? 0)}</span>
            <span>缓存 {fmtUsd(summary?.cache_read_cost_usd ?? 0)}</span>
            <span>输出 {fmtUsd(summary?.output_cost_usd ?? 0)}</span>
          </div>
        </div>

        <div className="card p-5">
          <div className="flex items-center justify-between text-xs font-medium text-gray-500 dark:text-gray-400">
            <span>总 Token 消耗</span>
            <span className="font-mono text-xs">入 / 缓 / 出</span>
          </div>
          <div className="mt-3 font-mono text-3xl font-bold tracking-tight tabular-nums">
            {loading && !summary ? "—" : fmtTokens(totalTok)}
          </div>
          <div className="mt-1">
            <DeltaBadge current={totalTok} previous={prevSummary?.total_tokens} />
          </div>
          <div className="mt-3 flex h-2 w-full overflow-hidden rounded-full bg-gray-100 dark:bg-white/[0.08]">
            <div style={{ width: `${crPct}%` }} className="bg-emerald-500" title="缓存命中" />
            <div style={{ width: `${inPct}%` }} className="bg-blue-600" title="新增输入" />
            <div style={{ width: `${outPct}%` }} className="bg-amber-500" title="输出" />
          </div>
          <div className="mt-2 flex justify-between font-mono text-xs text-gray-500 tabular-nums dark:text-gray-400">
            <span>入 {fmtTokens(summary?.input_tokens ?? 0)}</span>
            <span>缓 {fmtTokens(summary?.cache_read_tokens ?? 0)}</span>
            <span>出 {fmtTokens(summary?.output_tokens ?? 0)}</span>
          </div>
        </div>

        <div className="card p-5">
          <div className="text-xs font-medium text-gray-500 dark:text-gray-400">缓存命中率</div>
          <div className="mt-3 font-mono text-3xl font-bold tracking-tight tabular-nums text-emerald-600 dark:text-emerald-400">
            {(summary?.cache_hit_rate_pct ?? 0).toFixed(1)}%
          </div>
          <div className="mt-3 text-xs text-gray-500 tabular-nums dark:text-gray-400">
            已追踪{" "}
            <span className="font-mono font-medium text-gray-700 dark:text-gray-200">
              {(summary?.token_tracked_requests ?? 0).toLocaleString()}
            </span>{" "}
            / {(summary?.total_requests ?? 0).toLocaleString()} 次调用
          </div>
        </div>

        <div className="card p-5">
          <div className="text-xs font-medium text-gray-500 dark:text-gray-400">请求与活跃度</div>
          <div className="mt-3 flex items-baseline gap-2">
            <span className="font-mono text-3xl font-bold tracking-tight tabular-nums">
              {(summary?.total_requests ?? 0).toLocaleString()}
            </span>
            <span className="text-xs text-gray-500 dark:text-gray-400">次 LLM 调用</span>
          </div>
          <div className="mt-1">
            <DeltaBadge
              current={summary?.total_requests ?? 0}
              previous={prevSummary?.total_requests}
            />
          </div>
          <div className="mt-3 flex flex-wrap gap-x-3 text-xs text-gray-500 tabular-nums dark:text-gray-400">
            <span>{summary?.session_count ?? 0} 会话</span>
            <span>{summary?.project_count ?? 0} 项目</span>
            <span>{(summary?.tool_calls_total ?? 0).toLocaleString()} 工具</span>
          </div>
        </div>
      </div>

      <div className="grid grid-cols-1 gap-6 xl:grid-cols-12">
        <div className="card p-6 xl:col-span-8">
          <div className="mb-4 flex flex-wrap items-center justify-between gap-3">
            <div>
              <h2 className="text-base font-semibold">消耗趋势分析</h2>
              <p className="mt-0.5 text-xs text-gray-500 dark:text-gray-400">
                按本地时间聚合输入、缓存命中、输出与估算费用
              </p>
            </div>
            <div className="flex flex-wrap items-center gap-2">
              <div className="inline-flex rounded-lg bg-gray-100 p-1 dark:bg-white/[0.06]">
                {(
                  [
                    ["tokens", "Token"],
                    ["cost", "费用"],
                    ["requests", "请求数"],
                  ] as const
                ).map(([k, label]) => (
                  <button
                    key={k}
                    onClick={() => setMetric(k)}
                    className={`rounded-md px-3 py-1 text-xs font-medium transition ${
                      metric === k
                        ? "bg-white text-gray-900 shadow-xs dark:bg-white/15 dark:text-white"
                        : "text-gray-600 hover:text-gray-900 dark:text-gray-400 dark:hover:text-white"
                    }`}
                  >
                    {label}
                  </button>
                ))}
              </div>
              <div className="inline-flex rounded-lg bg-gray-100 p-1 dark:bg-white/[0.06]">
                {(
                  [
                    ["day", "按天"],
                    ["hour", "按小时"],
                  ] as const
                ).map(([g, label]) => (
                  <button
                    key={g}
                    onClick={() => onGranularityChange(g)}
                    className={`rounded-md px-3 py-1 text-xs font-medium transition ${
                      granularity === g
                        ? "bg-white text-gray-900 shadow-xs dark:bg-white/15 dark:text-white"
                        : "text-gray-600 hover:text-gray-900 dark:text-gray-400 dark:hover:text-white"
                    }`}
                  >
                    {label}
                  </button>
                ))}
              </div>
            </div>
          </div>
          <EChart option={trendOption} height={310} />
        </div>

        <div className="card flex flex-col justify-between p-6 xl:col-span-4">
          <div>
            <div className="flex items-start justify-between gap-2">
              <div>
                <h2 className="text-base font-semibold">当前账号配额</h2>
                {activeAccount ? (
                  <div className="mt-1 flex items-center gap-2">
                    <span className="h-2 w-2 rounded-full bg-emerald-500" />
                    <span className="truncate text-sm font-medium text-gray-800 dark:text-gray-200">
                      {activeAccount.email}
                    </span>
                    {activeAccount.quota?.subscription_tier && (
                      <span
                        className={`rounded px-1.5 py-0.5 font-mono text-[11px] font-semibold ${tierBadgeClass(
                          activeAccount.quota.subscription_tier
                        )}`}
                      >
                        {activeAccount.quota.subscription_tier}
                      </span>
                    )}
                  </div>
                ) : (
                  <p className="mt-1 text-xs text-gray-500">尚未导入本地 agy 账号</p>
                )}
              </div>

              {activeAccount && (
                <button
                  onClick={handleQuickRefresh}
                  disabled={refreshingQuota}
                  title="刷新当前账号实时额度"
                  className="flex h-8 w-8 items-center justify-center rounded-lg border border-gray-200 text-gray-500 transition hover:bg-gray-50 hover:text-gray-900 dark:border-white/10 dark:text-gray-400 dark:hover:bg-white/[0.06]"
                >
                  <RefreshCw className={`h-3.5 w-3.5 ${refreshingQuota ? "animate-spin" : ""}`} />
                </button>
              )}
            </div>

            {!activeAccount ? (
              <div className="card-muted mt-5 p-5 text-center">
                <p className="text-xs text-gray-500 dark:text-gray-400">
                  导入当前本机账号后，可在此直接监控 5h / 7d 与绘图剩余额度，并一键切换账号。
                </p>
                <button
                  onClick={onOpenAccounts}
                  className="btn-primary mt-4 h-9 px-4 text-xs"
                >
                  前往管理账号 <ArrowRight className="h-3.5 w-3.5" />
                </button>
              </div>
            ) : !activeAccount.quota ? (
              <div className="card-muted mt-5 p-5 text-center text-xs text-gray-500">
                点击右上角刷新图标获取最新实时额度
              </div>
            ) : (
              <div className="mt-4 space-y-3">
                {activeAccount.quota.groups.map((group) => {
                  const eff = effectiveGroupPct(group);
                  const tone = quotaTone(eff ?? 100);
                  return (
                    <div key={group.display_name} className="card-muted p-3">
                      <div className="mb-2 flex items-center justify-between gap-2">
                        <span className="truncate text-xs font-semibold text-gray-700 dark:text-gray-200">
                          {compactPoolLabel(group.display_name)}
                        </span>
                        {eff !== null && (
                          <span
                            className={`rounded px-1.5 py-0.5 font-mono text-[11px] font-bold leading-none tabular-nums ${tone.pill}`}
                          >
                            {formatQuotaPct(eff)}
                          </span>
                        )}
                      </div>
                      <PoolQuotaRows group={group} nowMs={nowMs} compact />
                    </div>
                  );
                })}

                {activeAccount.quota.image_models.length > 0 && (
                  <div className="card-muted p-3">
                    <div className="mb-2 flex items-center justify-between text-xs">
                      <span className="inline-flex items-center gap-1.5 font-semibold text-gray-700 dark:text-gray-200">
                        <ImageIcon className="h-3.5 w-3.5 text-gray-400" />
                        图片生成
                      </span>
                      <span className="text-[11px] text-gray-400">
                        共享额度
                      </span>
                    </div>
                    <ImageQuotaRows
                      models={activeAccount.quota.image_models}
                      nowMs={nowMs}
                      compact
                    />
                  </div>
                )}
              </div>
            )}
          </div>

          {activeAccount && (
            <div className="mt-5 space-y-2.5 border-t border-gray-200 pt-4 dark:border-white/[0.08]">
              {otherAccounts.length > 0 && (
                <div className="flex flex-wrap items-center gap-2">
                  <span className="text-xs text-gray-500">快捷切号：</span>
                  {otherAccounts.slice(0, 3).map((acc) => (
                    <button
                      key={acc.id}
                      onClick={() => handleQuickSwitch(acc)}
                      disabled={switchingId === acc.id}
                      className="inline-flex h-7 items-center gap-1 rounded-md border border-gray-200 bg-white px-2.5 text-xs font-medium text-gray-700 transition hover:border-gray-400 hover:text-gray-900 disabled:opacity-50 dark:border-white/10 dark:bg-white/[0.04] dark:text-gray-200 dark:hover:border-white/25 dark:hover:text-white"
                    >
                      <ArrowRightLeft className="h-3 w-3" />
                      {acc.email.split("@")[0]}
                    </button>
                  ))}
                </div>
              )}
              <button
                onClick={onOpenAccounts}
                className="flex h-9 w-full items-center justify-center gap-1.5 rounded-lg bg-gray-100 text-xs font-medium text-gray-700 transition hover:bg-gray-200 dark:bg-white/[0.06] dark:text-gray-200 dark:hover:bg-white/[0.1]"
              >
                查看全部 {vaultAccounts.length} 个账号与完整配额 <ArrowRight className="h-3.5 w-3.5" />
              </button>
            </div>
          )}
        </div>
      </div>

      <div className="grid grid-cols-1 gap-6 lg:grid-cols-12">
        <div className="card p-6 lg:col-span-7">
          <div className="mb-4 flex items-center justify-between">
            <h2 className="text-base font-semibold">模型消耗分布</h2>
            <span className="text-xs text-gray-500 dark:text-gray-400">
              共 {models.length} 个模型
            </span>
          </div>
          <div className="space-y-3">
            {models.slice(0, 8).map((m) => {
              const widthPct = Math.max(4, (m.total_tokens / maxModelTokens) * 100);
              return (
                <div key={m.model} className="space-y-1.5">
                  <div className="flex items-center justify-between gap-3 text-sm">
                    <div className="flex min-w-0 flex-wrap items-center gap-1.5">
                      <span className="truncate font-medium text-gray-900 dark:text-gray-100">
                        {m.model}
                      </span>
                      {m.variants && m.variants.length > 0 && (
                        <span className="inline-flex flex-wrap items-center gap-1">
                          {m.variants.slice(0, 3).map((v) => (
                            <VariantBadge
                              key={v.variant}
                              variant={v.variant}
                              modelVersion={v.model_version}
                              count={v.requests}
                              sharePct={v.share_pct}
                            />
                          ))}
                        </span>
                      )}
                      <span className="text-xs text-gray-500 tabular-nums dark:text-gray-400">
                        {m.requests.toLocaleString()} 次 · 命中 {m.cache_hit_rate_pct.toFixed(0)}%
                      </span>
                    </div>
                    <div className="shrink-0 font-mono text-sm tabular-nums">
                      <span className="font-semibold text-gray-900 dark:text-gray-100">
                        {fmtUsd(m.estimated_cost_usd)}
                      </span>
                      <span className="ml-2.5 text-xs text-gray-500">
                        {fmtTokens(m.total_tokens)}
                      </span>
                    </div>
                  </div>
                  <div className="h-1.5 w-full overflow-hidden rounded-full bg-gray-100 dark:bg-white/[0.06]">
                    <div
                      className="h-full rounded-full bg-zinc-700/80 dark:bg-zinc-300/80"
                      style={{ width: `${widthPct}%` }}
                    />
                  </div>
                </div>
              );
            })}
          </div>
        </div>

        <div className="card p-6 lg:col-span-5">
          <div className="mb-4 flex items-center justify-between">
            <h2 className="text-base font-semibold">项目消耗排行</h2>
            <span className="text-xs text-gray-500 dark:text-gray-400">
              {projects.length} 个工作区
            </span>
          </div>
          <div className="space-y-3">
            {projects.slice(0, PROJECT_RANK_LIMIT).map((p) => (
              <div key={p.project_name} className="space-y-1.5">
                <div className="flex items-center justify-between gap-3 text-sm">
                  <span className="truncate font-medium text-gray-900 dark:text-gray-100">
                    {p.project_name}
                  </span>
                  <span className="shrink-0 font-mono text-sm font-semibold tabular-nums text-gray-900 dark:text-gray-100">
                    {fmtUsd(p.estimated_cost_usd)}
                  </span>
                </div>
                <div className="h-1.5 w-full overflow-hidden rounded-full bg-gray-100 dark:bg-white/[0.06]">
                  <div
                    className="h-full rounded-full bg-zinc-700/80 dark:bg-zinc-300/80"
                    style={{ width: `${Math.max(4, (p.total_tokens / maxProjectTokens) * 100)}%` }}
                  />
                </div>
                <div className="font-mono text-xs text-gray-500 tabular-nums dark:text-gray-400">
                  {fmtTokens(p.total_tokens)} · {p.sessions} 会话 · {p.requests.toLocaleString()} 次
                </div>
              </div>
            ))}
          </div>
        </div>
      </div>

      {accounts.length > 0 && (
        <div className="card p-6">
          <div className="mb-4 flex items-center justify-between">
            <h2 className="text-base font-semibold">多账号消耗拆解</h2>
            <span className="text-xs text-gray-500 dark:text-gray-400">按本地采样归属统计</span>
          </div>
          <div className="grid grid-cols-1 gap-4 sm:grid-cols-2 lg:grid-cols-3">
            {accounts.map((a) => (
              <div
                key={a.account_email}
                className="card-muted flex items-center justify-between px-4 py-3.5"
              >
                <div className="min-w-0">
                  <div className="truncate font-mono text-sm font-semibold text-gray-900 dark:text-gray-100">
                    {a.account_email}
                  </div>
                  <div className="mt-1 text-xs text-gray-500 tabular-nums dark:text-gray-400">
                    {a.plan_tier ? `${a.plan_tier} · ` : ""}
                    {a.sessions} 会话 · {a.requests.toLocaleString()} 次 · 命中{" "}
                    {a.cache_hit_rate_pct.toFixed(0)}%
                  </div>
                </div>
                <div className="ml-3 shrink-0 text-right font-mono tabular-nums">
                  <div className="text-sm font-bold text-gray-900 dark:text-gray-100">
                    {fmtUsd(a.estimated_cost_usd)}
                  </div>
                  <div className="text-xs text-gray-500">{fmtTokens(a.total_tokens)}</div>
                </div>
              </div>
            ))}
          </div>
        </div>
      )}
    </div>
  );
}
