import { useEffect, useMemo, useState } from "react";
import type { EChartsCoreOption } from "echarts/core";
import { Activity, Clock, Gauge, History, Sparkles, TrendingDown } from "lucide-react";
import {
  QuotaOverview,
  QuotaPoolCycleStats,
  VaultAccount,
  VaultOverviewResponse,
  api,
  fmtRelativeTs,
} from "../../api";
import { EChart } from "../EChart";
import {
  clampPct,
  compactPoolLabel,
  formatQuotaPct,
  formatResetShort,
  quotaTone,
} from "./QuotaWidgets";

interface QuotaAnalyticsSectionProps {
  vault: VaultOverviewResponse | null;
  nowMs: number;
}

type CycleFamilyFilter = "all" | "gemini" | "claude";
type ScheduleFilter = "all" | "7d" | "5h";
type ChartPoolKey = "gemini-weekly" | "gemini-5h" | "3p-weekly" | "3p-5h" | "image";
type ChartRangeHours = 24 | 168;

interface PaceAssessment {
  label: string;
  detail: string;
  toneClass: string;
  projectedWastePct: number | null;
}

interface CycleAnalysisRow {
  key: string;
  accountEmail: string;
  shortAccount: string;
  poolKey: string;
  family: "gemini" | "claude";
  poolLabel: string;
  windowTag: "5H" | "7D";
  remainingPct: number | null;
  resetTime: string;
  pace: PaceAssessment | null;
  lastResetTs: number | null;
  lastWastedPct: number | null;
  avgWastedPct: number | null;
  avgUtilPct: number | null;
  completedCycles: number;
}

interface ResetScheduleItem {
  key: string;
  accountEmail: string;
  shortAccount: string;
  isActive: boolean;
  poolLabel: string;
  windowTag: "5H" | "7D" | "IMG";
  remainingPct: number;
  resetTime: string;
  resetMs: number;
}

const FIVE_HOUR_SECS = 5 * 3600;
const SEVEN_DAY_SECS = 7 * 86_400;

const ACCOUNT_PALETTE = [
  "#10b981",
  "#3b82f6",
  "#f59e0b",
  "#a855f7",
  "#ec4899",
  "#06b6d4",
];

const CHART_POOL_OPTIONS: { key: ChartPoolKey; label: string }[] = [
  { key: "gemini-weekly", label: "Gemini 7D" },
  { key: "gemini-5h", label: "Gemini 5H" },
  { key: "3p-weekly", label: "Claude / GPT 7D" },
  { key: "3p-5h", label: "Claude / GPT 5H" },
  { key: "image", label: "图片额度" },
];

function shortEmail(email: string): string {
  const idx = email.indexOf("@");
  return idx > 0 ? email.slice(0, idx) : email;
}

function fmtShortDateTime(tsSec: number): string {
  const d = new Date(tsSec * 1000);
  const mm = String(d.getMonth() + 1).padStart(2, "0");
  const dd = String(d.getDate()).padStart(2, "0");
  const hh = String(d.getHours()).padStart(2, "0");
  const mi = String(d.getMinutes()).padStart(2, "0");
  return `${mm}-${dd} ${hh}:${mi}`;
}

function useDocumentDarkMode(): boolean {
  const [dark, setDark] = useState(() =>
    typeof document !== "undefined" ? document.documentElement.classList.contains("dark") : true
  );

  useEffect(() => {
    if (typeof document === "undefined") return;
    const root = document.documentElement;
    const sync = () => setDark(root.classList.contains("dark"));
    sync();
    const obs = new MutationObserver(sync);
    obs.observe(root, { attributes: true, attributeFilter: ["class"] });
    return () => obs.disconnect();
  }, []);

  return dark;
}

function poolFamilyFromKey(poolKey: string): "gemini" | "claude" | null {
  const low = poolKey.toLowerCase();
  if (low.startsWith("gemini")) return "gemini";
  if (low.startsWith("3p") || low.includes("claude")) return "claude";
  return null;
}

function resolveLivePoolKey(groupDisplayName: string, windowName: string): string | null {
  const label = compactPoolLabel(groupDisplayName).toLowerCase();
  const isWeekly = windowName.toLowerCase() === "7d";
  if (label.startsWith("gemini")) {
    return isWeekly ? "gemini-weekly" : "gemini-5h";
  }
  if (label.includes("claude") || label.includes("gpt") || label.includes("3p")) {
    return isWeekly ? "3p-weekly" : "3p-5h";
  }
  return null;
}

function evaluatePace(
  remainingPct: number | null,
  resetTime: string,
  windowTag: "5H" | "7D",
  nowMs: number
): PaceAssessment | null {
  if (remainingPct === null) return null;
  if (remainingPct <= 0.5) {
    return {
      label: "已耗尽",
      detail: "等待重置",
      toneClass: "bg-rose-50 text-rose-700 dark:bg-rose-500/15 dark:text-rose-300",
      projectedWastePct: 0,
    };
  }
  const resetMs = resetTime ? Date.parse(resetTime) : Number.NaN;
  if (Number.isNaN(resetMs) || resetMs <= nowMs) {
    if (remainingPct >= 99.5) {
      return {
        label: "满额待用",
        detail: "尚未消耗",
        toneClass: "bg-zinc-100 text-zinc-600 dark:bg-white/[0.06] dark:text-zinc-300",
        projectedWastePct: null,
      };
    }
    return null;
  }

  const windowSec = windowTag === "7D" ? SEVEN_DAY_SECS : FIVE_HOUR_SECS;
  const remSec = Math.max(0, (resetMs - nowMs) / 1000);
  const elapsedPct = clampPct(((windowSec - remSec) / windowSec) * 100);
  const usedPct = clampPct(100 - remainingPct);

  if (remainingPct >= 99.5) {
    if (elapsedPct >= 15) {
      return {
        label: "闲置浪费",
        detail: `周期已过 ${Math.round(elapsedPct)}%`,
        toneClass: "bg-sky-50 text-sky-700 dark:bg-sky-500/15 dark:text-sky-300",
        projectedWastePct: 100,
      };
    }
    return {
      label: "满额就绪",
      detail: `周期已过 ${Math.round(elapsedPct)}%`,
      toneClass: "bg-zinc-100 text-zinc-600 dark:bg-white/[0.06] dark:text-zinc-300",
      projectedWastePct: null,
    };
  }

  const delta = usedPct - elapsedPct;
  if (delta >= 18) {
    return {
      label: "消耗偏快",
      detail: `已用 ${Math.round(usedPct)}% / 时过 ${Math.round(elapsedPct)}%`,
      toneClass: "bg-amber-50 text-amber-700 dark:bg-amber-500/15 dark:text-amber-300",
      projectedWastePct: 0,
    };
  }

  if (elapsedPct >= 25 && elapsedPct - usedPct >= 20) {
    const projectedUsed = clampPct((usedPct / Math.max(elapsedPct, 1)) * 100);
    const projectedWaste = Math.round(clampPct(100 - projectedUsed));
    return {
      label: `预计剩 ${projectedWaste}%`,
      detail: `已用 ${Math.round(usedPct)}% / 时过 ${Math.round(elapsedPct)}%`,
      toneClass: "bg-sky-50 text-sky-700 dark:bg-sky-500/15 dark:text-sky-300",
      projectedWastePct: projectedWaste,
    };
  }

  return {
    label: "节奏均衡",
    detail: `已用 ${Math.round(usedPct)}% / 时过 ${Math.round(elapsedPct)}%`,
    toneClass: "bg-emerald-50 text-emerald-700 dark:bg-emerald-500/15 dark:text-emerald-300",
    projectedWastePct: null,
  };
}

function buildCycleRows(
  accounts: VaultAccount[],
  cycles: QuotaPoolCycleStats[],
  nowMs: number
): CycleAnalysisRow[] {
  const cycleMap = new Map<string, QuotaPoolCycleStats>();
  for (const c of cycles) {
    cycleMap.set(`${c.account_email}|${c.pool}`, c);
  }

  const liveMap = new Map<string, { remainingPct: number; resetTime: string }>();
  const accountSet = new Set<string>();
  for (const acc of accounts) {
    accountSet.add(acc.email);
    const groups = acc.quota?.groups ?? [];
    for (const g of groups) {
      for (const b of g.buckets) {
        const poolKey = resolveLivePoolKey(g.display_name, b.window);
        if (!poolKey) continue;
        liveMap.set(`${acc.email}|${poolKey}`, {
          remainingPct: clampPct(b.remaining_fraction * 100),
          resetTime: b.reset_time || "",
        });
      }
    }
  }
  for (const c of cycles) {
    if (poolFamilyFromKey(c.pool)) {
      accountSet.add(c.account_email);
    }
  }

  const orderedPools: { key: string; family: "gemini" | "claude"; label: string; windowTag: "5H" | "7D" }[] = [
    { key: "gemini-weekly", family: "gemini", label: "Gemini", windowTag: "7D" },
    { key: "3p-weekly", family: "claude", label: "Claude / GPT", windowTag: "7D" },
    { key: "gemini-5h", family: "gemini", label: "Gemini", windowTag: "5H" },
    { key: "3p-5h", family: "claude", label: "Claude / GPT", windowTag: "5H" },
  ];

  const rows: CycleAnalysisRow[] = [];
  for (const email of accountSet) {
    for (const p of orderedPools) {
      const k = `${email}|${p.key}`;
      const live = liveMap.get(k);
      const stat = cycleMap.get(k);
      if (!live && !stat) continue;
      rows.push({
        key: k,
        accountEmail: email,
        shortAccount: shortEmail(email),
        poolKey: p.key,
        family: p.family,
        poolLabel: p.label,
        windowTag: p.windowTag,
        remainingPct: live ? live.remainingPct : null,
        resetTime: live?.resetTime || "",
        pace: evaluatePace(live ? live.remainingPct : null, live?.resetTime || "", p.windowTag, nowMs),
        lastResetTs: stat?.last_reset_ts ?? null,
        lastWastedPct: stat?.last_wasted_pct ?? null,
        avgWastedPct: stat?.avg_wasted_pct ?? null,
        avgUtilPct: stat?.avg_utilization_pct ?? null,
        completedCycles: stat?.completed_cycles ?? 0,
      });
    }
  }

  rows.sort((a, b) => {
    if (a.windowTag !== b.windowTag) return a.windowTag === "7D" ? -1 : 1;
    const wasteA = a.pace?.projectedWastePct ?? a.lastWastedPct ?? -1;
    const wasteB = b.pace?.projectedWastePct ?? b.lastWastedPct ?? -1;
    if (wasteA !== wasteB) return wasteB - wasteA;
    return a.shortAccount.localeCompare(b.shortAccount);
  });

  return rows;
}

function buildResetSchedule(accounts: VaultAccount[], nowMs: number): ResetScheduleItem[] {
  const items: ResetScheduleItem[] = [];
  for (const acc of accounts) {
    const q = acc.quota;
    if (!q) continue;
    for (const g of q.groups) {
      const poolLabel = compactPoolLabel(g.display_name);
      for (const b of g.buckets) {
        if (!b.reset_time) continue;
        const resetMs = Date.parse(b.reset_time);
        if (Number.isNaN(resetMs) || resetMs <= nowMs) continue;
        const windowTag = b.window.toLowerCase() === "7d" ? "7D" : "5H";
        items.push({
          key: `${acc.email}|${poolLabel}|${windowTag}`,
          accountEmail: acc.email,
          shortAccount: shortEmail(acc.email),
          isActive: acc.is_active,
          poolLabel,
          windowTag,
          remainingPct: clampPct(b.remaining_fraction * 100),
          resetTime: b.reset_time,
          resetMs,
        });
      }
    }
    const imgModel = q.image_models.find((m) => m.reset_time);
    if (imgModel?.reset_time) {
      const resetMs = Date.parse(imgModel.reset_time);
      if (!Number.isNaN(resetMs) && resetMs > nowMs) {
        items.push({
          key: `${acc.email}|image`,
          accountEmail: acc.email,
          shortAccount: shortEmail(acc.email),
          isActive: acc.is_active,
          poolLabel: "图片额度",
          windowTag: "IMG",
          remainingPct: clampPct(imgModel.remaining_fraction * 100),
          resetTime: imgModel.reset_time,
          resetMs,
        });
      }
    }
  }
  items.sort((a, b) => a.resetMs - b.resetMs);
  return items;
}

export function QuotaAnalyticsSection({ vault, nowMs }: QuotaAnalyticsSectionProps) {
  const dark = useDocumentDarkMode();
  const [rangeHours, setRangeHours] = useState<ChartRangeHours>(168);
  const [chartPool, setChartPool] = useState<ChartPoolKey>("gemini-weekly");
  const [cycleFamily, setCycleFamily] = useState<CycleFamilyFilter>("all");
  const [scheduleFilter, setScheduleFilter] = useState<ScheduleFilter>("all");
  const [quotaData, setQuotaData] = useState<QuotaOverview | null>(null);
  const [loading, setLoading] = useState(false);

  const accounts = vault?.accounts ?? [];
  const vaultFingerprint = useMemo(
    () => accounts.map((a) => `${a.id}:${a.quota?.fetched_at ?? 0}`).join("|"),
    [accounts]
  );

  useEffect(() => {
    if (accounts.length === 0) return;
    let cancelled = false;
    setLoading(true);
    api
      .quota(rangeHours)
      .then((res) => {
        if (!cancelled) setQuotaData(res);
      })
      .catch(() => {
        // Keep last valid snapshot if transient fetch fails
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [rangeHours, vaultFingerprint, accounts.length]);

  const cycleRows = useMemo(
    () => buildCycleRows(accounts, quotaData?.cycles ?? [], nowMs),
    [accounts, quotaData?.cycles, nowMs]
  );

  const filteredCycleRows = useMemo(() => {
    if (cycleFamily === "all") return cycleRows;
    return cycleRows.filter((r) => r.family === cycleFamily);
  }, [cycleRows, cycleFamily]);

  const scheduleItems = useMemo(() => buildResetSchedule(accounts, nowMs), [accounts, nowMs]);

  const filteredSchedule = useMemo(() => {
    if (scheduleFilter === "all") return scheduleItems;
    const tag = scheduleFilter === "7d" ? "7D" : "5H";
    return scheduleItems.filter((item) => item.windowTag === tag);
  }, [scheduleItems, scheduleFilter]);

  const kpiSummary = useMemo(() => {
    const completedRows = cycleRows.filter((r) => r.completedCycles > 0 && r.avgUtilPct !== null);
    let weightedUtil = 0;
    let totalCycles = 0;
    for (const r of completedRows) {
      weightedUtil += (r.avgUtilPct ?? 0) * r.completedCycles;
      totalCycles += r.completedCycles;
    }
    const avgUtilPct = totalCycles > 0 ? Math.round(weightedUtil / totalCycles) : null;

    const idleCandidate = cycleRows
      .filter((r) => r.windowTag === "7D" && (r.pace?.projectedWastePct ?? 0) >= 35)
      .sort((a, b) => (b.pace?.projectedWastePct ?? 0) - (a.pace?.projectedWastePct ?? 0))[0];

    const lastWasteCandidate = cycleRows
      .filter((r) => r.lastWastedPct !== null && r.lastWastedPct > 0)
      .sort((a, b) => (b.lastWastedPct ?? 0) - (a.lastWastedPct ?? 0))[0];

    const nextRecovery =
      scheduleItems.find((i) => i.remainingPct <= 15 && i.windowTag === "7D") ??
      scheduleItems.find((i) => i.remainingPct <= 15) ??
      scheduleItems.find((i) => i.windowTag === "7D") ??
      scheduleItems[0] ??
      null;

    return {
      avgUtilPct,
      totalCycles,
      idleCandidate,
      lastWasteCandidate,
      nextRecovery,
    };
  }, [cycleRows, scheduleItems]);

  const chartOption = useMemo<EChartsCoreOption>(() => {
    const history = quotaData?.history ?? [];
    const byAccount = new Map<string, [number, number][]>();

    for (const pt of history) {
      if (!pt.account_email || pt.account_email === "(unknown)") continue;
      const matchesPool =
        chartPool === "image" ? pt.pool.startsWith("image:") : pt.pool === chartPool;
      if (!matchesPool) continue;
      const arr = byAccount.get(pt.account_email) ?? [];
      arr.push([pt.ts * 1000, Number(clampPct(pt.remaining_fraction * 100).toFixed(1))]);
      byAccount.set(pt.account_email, arr);
    }

    const accountList = Array.from(byAccount.keys()).sort();
    const axisColor = dark ? "#71717a" : "#71717a";
    const splitLine = dark ? "rgba(255,255,255,0.06)" : "rgba(0,0,0,0.06)";
    const tooltipBg = dark ? "#18181b" : "#ffffff";
    const tooltipBorder = dark ? "rgba(255,255,255,0.12)" : "#e4e4e7";
    const tooltipText = dark ? "#f4f4f5" : "#18181b";

    return {
      animationDuration: 280,
      tooltip: {
        trigger: "axis",
        backgroundColor: tooltipBg,
        borderColor: tooltipBorder,
        borderWidth: 1,
        textStyle: { color: tooltipText, fontSize: 12 },
        extraCssText: "border-radius: 10px; box-shadow: 0 8px 24px rgba(0,0,0,0.16);",
        valueFormatter: (value: unknown) =>
          typeof value === "number" ? `${value.toFixed(1)}%` : String(value ?? "—"),
      },
      legend: {
        top: 0,
        right: 0,
        textStyle: { color: axisColor, fontSize: 11 },
        itemWidth: 10,
        itemHeight: 10,
        icon: "roundRect",
      },
      grid: { left: 42, right: 16, top: 32, bottom: 24, containLabel: true },
      xAxis: {
        type: "time",
        axisLine: { lineStyle: { color: splitLine } },
        axisTick: { show: false },
        axisLabel: {
          color: axisColor,
          fontSize: 11,
          formatter: (val: number) => fmtShortDateTime(Math.floor(val / 1000)),
        },
      },
      yAxis: {
        type: "value",
        min: 0,
        max: 100,
        splitNumber: 4,
        splitLine: { lineStyle: { color: splitLine, type: "dashed" } },
        axisLabel: {
          color: axisColor,
          fontSize: 11,
          formatter: (val: number) => `${val}%`,
        },
      },
      series: accountList.map((email, idx) => {
        const color = ACCOUNT_PALETTE[idx % ACCOUNT_PALETTE.length];
        const raw = byAccount.get(email) ?? [];
        const deduped: [number, number][] = [];
        for (const pt of raw) {
          const prev = deduped[deduped.length - 1];
          if (prev && prev[0] === pt[0]) {
            prev[1] = Math.min(prev[1], pt[1]);
          } else {
            deduped.push(pt);
          }
        }
        return {
          name: shortEmail(email),
          type: "line",
          showSymbol: deduped.length <= 2,
          smooth: 0.15,
          lineStyle: { width: 2, color },
          itemStyle: { color },
          areaStyle: {
            color,
            opacity: dark ? 0.08 : 0.1,
          },
          data: deduped,
        };
      }),
    };
  }, [quotaData?.history, chartPool, dark]);

  const hasChartData = useMemo(() => {
    const series = (chartOption as { series?: { data?: unknown[] }[] }).series;
    return Array.isArray(series) && series.some((s) => Array.isArray(s.data) && s.data.length > 0);
  }, [chartOption]);

  if (accounts.length === 0) return null;

  return (
    <div className="space-y-4">
      <div className="grid grid-cols-1 gap-3 md:grid-cols-3">
        <div className="card px-4 py-3.5">
          <div className="flex items-center justify-between text-xs text-zinc-500 dark:text-zinc-400">
            <span>近 30 天平均配额利用率</span>
            <Gauge className="h-3.5 w-3.5 text-emerald-500" />
          </div>
          <div className="mt-2 flex items-baseline gap-2">
            <span className="font-mono text-2xl font-semibold text-zinc-900 dark:text-zinc-100">
              {kpiSummary.avgUtilPct !== null ? `${kpiSummary.avgUtilPct}%` : "—"}
            </span>
            <span className="text-xs text-zinc-500 dark:text-zinc-400">
              {kpiSummary.totalCycles > 0
                ? `基于 ${kpiSummary.totalCycles} 个已完成周期`
                : "等待更多周期数据"}
            </span>
          </div>
        </div>

        <div className="card px-4 py-3.5">
          <div className="flex items-center justify-between text-xs text-zinc-500 dark:text-zinc-400">
            <span>闲置 / 浪费风险提醒</span>
            <TrendingDown className="h-3.5 w-3.5 text-sky-500" />
          </div>
          {kpiSummary.idleCandidate ? (
            <div className="mt-2 space-y-0.5">
              <div className="flex items-center gap-1.5 text-sm font-medium text-zinc-900 dark:text-zinc-100">
                <span className="truncate">{kpiSummary.idleCandidate.shortAccount}</span>
                <span className="rounded bg-sky-50 px-1.5 py-0.5 font-mono text-[10px] font-medium text-sky-700 dark:bg-sky-500/15 dark:text-sky-300">
                  {kpiSummary.idleCandidate.poolLabel} {kpiSummary.idleCandidate.windowTag}
                </span>
              </div>
              <div className="text-xs text-zinc-500 dark:text-zinc-400">
                当前剩{" "}
                <span className="font-mono text-zinc-700 dark:text-zinc-200">
                  {formatQuotaPct(kpiSummary.idleCandidate.remainingPct ?? 0)}
                </span>{" "}
                · {kpiSummary.idleCandidate.pace?.label}，建议优先消耗
              </div>
            </div>
          ) : kpiSummary.lastWasteCandidate ? (
            <div className="mt-2 space-y-0.5">
              <div className="flex items-center gap-1.5 text-sm font-medium text-zinc-900 dark:text-zinc-100">
                <span className="truncate">{kpiSummary.lastWasteCandidate.shortAccount}</span>
                <span className="rounded bg-amber-50 px-1.5 py-0.5 font-mono text-[10px] font-medium text-amber-700 dark:bg-amber-500/15 dark:text-amber-300">
                  {kpiSummary.lastWasteCandidate.poolLabel} {kpiSummary.lastWasteCandidate.windowTag}
                </span>
              </div>
              <div className="text-xs text-zinc-500 dark:text-zinc-400">
                上周期重置前剩{" "}
                <span className="font-mono text-zinc-700 dark:text-zinc-200">
                  {formatQuotaPct(kpiSummary.lastWasteCandidate.lastWastedPct ?? 0)}
                </span>{" "}
                未用完
              </div>
            </div>
          ) : (
            <div className="mt-2 text-sm text-zinc-500 dark:text-zinc-400">
              当前无明显闲置浪费
            </div>
          )}
        </div>

        <div className="card px-4 py-3.5">
          <div className="flex items-center justify-between text-xs text-zinc-500 dark:text-zinc-400">
            <span>最近满血恢复窗口</span>
            <Sparkles className="h-3.5 w-3.5 text-amber-500" />
          </div>
          {kpiSummary.nextRecovery ? (
            <div className="mt-2 space-y-0.5">
              <div className="flex items-center gap-2">
                <span className="font-mono text-xl font-semibold text-zinc-900 dark:text-zinc-100">
                  {formatResetShort(kpiSummary.nextRecovery.resetTime, nowMs)}
                </span>
                <span className="truncate text-xs font-medium text-zinc-700 dark:text-zinc-200">
                  {kpiSummary.nextRecovery.shortAccount} · {kpiSummary.nextRecovery.poolLabel}{" "}
                  {kpiSummary.nextRecovery.windowTag}
                </span>
              </div>
              <div className="text-xs text-zinc-500 dark:text-zinc-400">
                当前剩{" "}
                <span className="font-mono">
                  {formatQuotaPct(kpiSummary.nextRecovery.remainingPct)}
                </span>{" "}
                · {fmtShortDateTime(Math.floor(kpiSummary.nextRecovery.resetMs / 1000))} 重置
              </div>
            </div>
          ) : (
            <div className="mt-2 text-sm text-zinc-500 dark:text-zinc-400">
              暂无倒计时中的重置窗口
            </div>
          )}
        </div>
      </div>

      <div className="grid grid-cols-1 gap-4 xl:grid-cols-12">
        <div className="card flex flex-col overflow-hidden xl:col-span-7">
          <div className="flex flex-wrap items-center justify-between gap-2 border-b border-zinc-200/80 px-4 py-3 dark:border-white/[0.06]">
            <div className="flex items-center gap-2">
              <History className="h-4 w-4 text-zinc-400" />
              <div>
                <h2 className="text-sm font-medium text-zinc-900 dark:text-zinc-100">
                  周期重置与浪费分析
                </h2>
                <p className="text-[11px] text-zinc-500 dark:text-zinc-400">
                  对比本周期消耗节奏与上周期重置前剩余（未用完浪费）
                </p>
              </div>
            </div>
            <div className="inline-flex items-center rounded-md border border-zinc-200/80 bg-zinc-50 p-0.5 text-[11px] dark:border-white/[0.08] dark:bg-white/[0.03]">
              {(
                [
                  { id: "all", label: "全部" },
                  { id: "gemini", label: "Gemini" },
                  { id: "claude", label: "Claude / GPT" },
                ] as const
              ).map((tab) => (
                <button
                  key={tab.id}
                  type="button"
                  onClick={() => setCycleFamily(tab.id)}
                  className={`rounded px-2 py-0.5 transition ${
                    cycleFamily === tab.id
                      ? "bg-white font-medium text-zinc-900 shadow-2xs dark:bg-white/10 dark:text-zinc-100"
                      : "text-zinc-500 hover:text-zinc-800 dark:text-zinc-400 dark:hover:text-zinc-200"
                  }`}
                >
                  {tab.label}
                </button>
              ))}
            </div>
          </div>

          <div className="overflow-x-auto">
            <table className="w-full min-w-[540px] border-collapse text-left text-xs">
              <thead>
                <tr className="border-b border-zinc-200/80 bg-zinc-50/70 text-[11px] text-zinc-500 dark:border-white/[0.06] dark:bg-white/[0.02] dark:text-zinc-400">
                  <th className="px-4 py-2 font-medium">账号 / 池子</th>
                  <th className="px-3 py-2 font-medium">本周期节奏</th>
                  <th className="px-3 py-2 font-medium">上次重置</th>
                  <th className="px-3 py-2 text-right font-medium">上周期浪费</th>
                  <th className="px-4 py-2 text-right font-medium">历史利用率</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-zinc-200/70 dark:divide-white/[0.05]">
                {filteredCycleRows.map((row) => {
                  const wasteTone =
                    row.lastWastedPct === null
                      ? "text-zinc-400"
                      : row.lastWastedPct <= 5
                      ? "text-emerald-600 dark:text-emerald-400"
                      : row.lastWastedPct <= 25
                      ? "text-amber-600 dark:text-amber-400"
                      : "text-sky-600 dark:text-sky-400";
                  return (
                    <tr
                      key={row.key}
                      className="transition hover:bg-zinc-50/80 dark:hover:bg-white/[0.02]"
                    >
                      <td className="px-4 py-2.5">
                        <div className="flex items-center gap-1.5">
                          <span className="max-w-[120px] truncate font-medium text-zinc-800 dark:text-zinc-200">
                            {row.shortAccount}
                          </span>
                          <span className="rounded bg-zinc-100 px-1.5 py-0.5 font-mono text-[10px] text-zinc-600 dark:bg-white/[0.07] dark:text-zinc-300">
                            {row.poolLabel} {row.windowTag}
                          </span>
                        </div>
                      </td>
                      <td className="px-3 py-2.5">
                        {row.pace ? (
                          <div className="flex flex-col gap-0.5">
                            <span
                              className={`inline-flex w-fit items-center rounded px-1.5 py-0.5 text-[10px] font-medium ${row.pace.toneClass}`}
                            >
                              {row.pace.label}
                            </span>
                            <span className="font-mono text-[10px] text-zinc-400">
                              {row.pace.detail}
                            </span>
                          </div>
                        ) : (
                          <span className="text-zinc-400">—</span>
                        )}
                      </td>
                      <td className="px-3 py-2.5 font-mono">
                        {row.lastResetTs ? (
                          <div className="flex flex-col">
                            <span className="text-zinc-700 dark:text-zinc-200">
                              {fmtShortDateTime(row.lastResetTs)}
                            </span>
                            <span className="text-[10px] text-zinc-400">
                              {fmtRelativeTs(row.lastResetTs)}
                            </span>
                          </div>
                        ) : (
                          <span className="text-zinc-400">暂无记录</span>
                        )}
                      </td>
                      <td className={`px-3 py-2.5 text-right font-mono font-medium ${wasteTone}`}>
                        {row.lastWastedPct !== null ? formatQuotaPct(row.lastWastedPct) : "—"}
                      </td>
                      <td className="px-4 py-2.5 text-right font-mono">
                        {row.avgUtilPct !== null ? (
                          <div className="inline-flex flex-col items-end">
                            <span className="text-zinc-700 dark:text-zinc-200">
                              {Math.round(row.avgUtilPct)}%
                            </span>
                            <span className="text-[10px] text-zinc-400">
                              {row.completedCycles} 周期
                            </span>
                          </div>
                        ) : (
                          <span className="text-zinc-400">—</span>
                        )}
                      </td>
                    </tr>
                  );
                })}
                {filteredCycleRows.length === 0 && (
                  <tr>
                    <td colSpan={5} className="px-4 py-8 text-center text-xs text-zinc-400">
                      {loading ? "正在分析历史配额周期…" : "暂无可分析的配额周期数据"}
                    </td>
                  </tr>
                )}
              </tbody>
            </table>
          </div>
        </div>

        <div className="card flex flex-col overflow-hidden xl:col-span-5">
          <div className="flex flex-wrap items-center justify-between gap-2 border-b border-zinc-200/80 px-4 py-3 dark:border-white/[0.06]">
            <div className="flex items-center gap-2">
              <Clock className="h-4 w-4 text-zinc-400" />
              <div>
                <h2 className="text-sm font-medium text-zinc-900 dark:text-zinc-100">
                  重置接力时间线
                </h2>
                <p className="text-[11px] text-zinc-500 dark:text-zinc-400">
                  按恢复先后排序，方便规划多账号切号节奏
                </p>
              </div>
            </div>
            <div className="inline-flex items-center rounded-md border border-zinc-200/80 bg-zinc-50 p-0.5 text-[11px] dark:border-white/[0.08] dark:bg-white/[0.03]">
              {(
                [
                  { id: "all", label: "全部" },
                  { id: "7d", label: "7D" },
                  { id: "5h", label: "5H" },
                ] as const
              ).map((tab) => (
                <button
                  key={tab.id}
                  type="button"
                  onClick={() => setScheduleFilter(tab.id)}
                  className={`rounded px-2 py-0.5 transition ${
                    scheduleFilter === tab.id
                      ? "bg-white font-medium text-zinc-900 shadow-2xs dark:bg-white/10 dark:text-zinc-100"
                      : "text-zinc-500 hover:text-zinc-800 dark:text-zinc-400 dark:hover:text-zinc-200"
                  }`}
                >
                  {tab.label}
                </button>
              ))}
            </div>
          </div>

          {filteredSchedule.length === 0 ? (
            <div className="flex flex-1 items-center justify-center px-4 py-10 text-center text-xs text-zinc-400">
              暂无倒计时中的重置窗口
            </div>
          ) : (
            <div className="relative flex-1 xl:min-h-[360px]">
              <div className="max-h-[360px] overflow-y-auto px-4 py-3 [scrollbar-width:thin] xl:absolute xl:inset-0 xl:max-h-none">
                <ol className="relative space-y-2.5 border-l border-zinc-200/80 pl-4 dark:border-white/[0.08]">
                  {filteredSchedule.map((item) => {
                    const tone = quotaTone(item.remainingPct);
                    const isRecovering = item.remainingPct <= 15;
                    return (
                      <li key={item.key} className="relative">
                        <span
                          className={`absolute -left-[21px] top-2 h-2.5 w-2.5 rounded-full ring-4 ring-white dark:ring-[#141519] ${
                            isRecovering ? "bg-rose-500" : tone.bar
                          }`}
                        />
                        <div className="flex items-center justify-between gap-2 rounded-lg border border-zinc-200/70 bg-zinc-50/60 px-3 py-2 text-xs dark:border-white/[0.06] dark:bg-white/[0.02]">
                          <div className="min-w-0 flex-1">
                            <div className="flex items-center gap-1.5">
                              <span className="truncate font-medium text-zinc-800 dark:text-zinc-200">
                                {item.shortAccount}
                              </span>
                              {item.isActive && (
                                <span className="h-1.5 w-1.5 shrink-0 rounded-full bg-emerald-500" />
                              )}
                              <span className="rounded bg-zinc-200/70 px-1.5 py-0.5 font-mono text-[10px] text-zinc-700 dark:bg-white/[0.08] dark:text-zinc-300">
                                {item.poolLabel} {item.windowTag}
                              </span>
                            </div>
                            <div className="mt-1 flex items-center gap-2 text-[11px] text-zinc-500 dark:text-zinc-400">
                              <span className={`font-mono font-medium ${tone.text}`}>
                                剩 {formatQuotaPct(item.remainingPct)}
                              </span>
                              <span>·</span>
                              <span className="font-mono">
                                {fmtShortDateTime(Math.floor(item.resetMs / 1000))}
                              </span>
                              {isRecovering && (
                                <span className="rounded bg-emerald-50 px-1.5 py-0.5 text-[10px] font-medium text-emerald-700 dark:bg-emerald-500/15 dark:text-emerald-300">
                                  满血恢复
                                </span>
                              )}
                            </div>
                          </div>
                          <div className="shrink-0 text-right font-mono text-sm font-semibold text-zinc-900 dark:text-zinc-100">
                            {formatResetShort(item.resetTime, nowMs)}
                          </div>
                        </div>
                      </li>
                    );
                  })}
                </ol>
              </div>
            </div>
          )}
        </div>
      </div>

      <div className="card overflow-hidden">
        <div className="flex flex-wrap items-center justify-between gap-2 border-b border-zinc-200/80 px-4 py-3 dark:border-white/[0.06]">
          <div className="flex items-center gap-2">
            <Activity className="h-4 w-4 text-zinc-400" />
            <div>
              <h2 className="text-sm font-medium text-zinc-900 dark:text-zinc-100">
                多账号历史配额趋势
              </h2>
              <p className="text-[11px] text-zinc-500 dark:text-zinc-400">
                折线回弹处即为周期重置点，回弹前的剩余高度反映未用完配额
              </p>
            </div>
          </div>

          <div className="flex flex-wrap items-center gap-2">
            <div className="inline-flex items-center rounded-md border border-zinc-200/80 bg-zinc-50 p-0.5 text-[11px] dark:border-white/[0.08] dark:bg-white/[0.03]">
              {CHART_POOL_OPTIONS.map((opt) => (
                <button
                  key={opt.key}
                  type="button"
                  onClick={() => setChartPool(opt.key)}
                  className={`rounded px-2 py-0.5 transition ${
                    chartPool === opt.key
                      ? "bg-white font-medium text-zinc-900 shadow-2xs dark:bg-white/10 dark:text-zinc-100"
                      : "text-zinc-500 hover:text-zinc-800 dark:text-zinc-400 dark:hover:text-zinc-200"
                  }`}
                >
                  {opt.label}
                </button>
              ))}
            </div>

            <div className="inline-flex items-center rounded-md border border-zinc-200/80 bg-zinc-50 p-0.5 text-[11px] dark:border-white/[0.08] dark:bg-white/[0.03]">
              {(
                [
                  { hours: 24, label: "24h" },
                  { hours: 168, label: "7d" },
                ] as const
              ).map((r) => (
                <button
                  key={r.hours}
                  type="button"
                  onClick={() => setRangeHours(r.hours)}
                  className={`rounded px-2 py-0.5 font-mono transition ${
                    rangeHours === r.hours
                      ? "bg-white font-medium text-zinc-900 shadow-2xs dark:bg-white/10 dark:text-zinc-100"
                      : "text-zinc-500 hover:text-zinc-800 dark:text-zinc-400 dark:hover:text-zinc-200"
                  }`}
                >
                  {r.label}
                </button>
              ))}
            </div>
          </div>
        </div>

        <div className="px-3 py-3">
          {hasChartData ? (
            <EChart option={chartOption} height={240} />
          ) : (
            <div className="flex h-[200px] items-center justify-center text-xs text-zinc-400">
              {loading ? "正在加载历史配额曲线…" : "该时间范围内暂无此池子的历史配额快照"}
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
