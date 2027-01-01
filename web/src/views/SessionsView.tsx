import { Fragment, useEffect, useMemo, useState } from "react";
import {
  AlertCircle,
  ArrowLeft,
  Check,
  ChevronDown,
  ChevronRight,
  Copy,
  GitBranch,
  Layers,
  Loader2,
  PanelLeftClose,
  PanelLeftOpen,
  Search,
  X,
} from "lucide-react";
import {
  FilterState,
  SessionDetail,
  SessionRow,
  api,
  fmtTime,
  fmtTokens,
  fmtUsd,
} from "../api";
import { EChart } from "../components/EChart";
import { TokenAdvisorPanel } from "../components/TokenAdvisorPanel";
import { VariantBadge } from "../components/VariantBadge";
import { copyText } from "../lib/clipboard";
import { pushToast } from "../lib/toast";

interface SessionsViewProps {
  filter: FilterState;
  refreshKey: number;
  dark: boolean;
  initialSessionId: string | null;
  onClearInitialSession: () => void;
  onOpenCompactConfig: () => void;
}

const COMPACT_MIN_PREV_TOKENS = 60_000;
const COMPACT_DROP_RATIO = 0.7;
const COMPACT_MIN_DROP_TOKENS = 30_000;

const SUBAGENT_ROLE_LABELS: Record<string, string> = {
  research: "调研",
  "image-generator": "生图",
  self: "委派",
  "code-investigator": "代码排查",
};

interface CompactionEvent {
  arrayIndex: number;
  stepIndex: number;
  beforeTokens: number;
  afterTokens: number;
}

function formatAgentRole(agentName: string): string {
  if (!agentName) return "子任务";
  return SUBAGENT_ROLE_LABELS[agentName] ?? agentName;
}

export function SessionsView({
  filter,
  refreshKey,
  dark,
  initialSessionId,
  onClearInitialSession,
  onOpenCompactConfig,
}: SessionsViewProps) {
  const [includeSubagents, setIncludeSubagents] = useState(true);
  const [sort, setSort] = useState("recent");
  const [search, setSearch] = useState("");
  const [sessions, setSessions] = useState<SessionRow[]>([]);
  const [selectedId, setSelectedId] = useState<string | null>(initialSessionId);
  const [detail, setDetail] = useState<SessionDetail | null>(null);
  const [expandedStep, setExpandedStep] = useState<number | null>(null);
  const [loadingList, setLoadingList] = useState(false);
  const [loadingDetail, setLoadingDetail] = useState(false);
  const [listCollapsed, setListCollapsed] = useState(false);
  const [copiedResume, setCopiedResume] = useState(false);
  const [loadError, setLoadError] = useState("");

  useEffect(() => {
    if (initialSessionId) {
      setSelectedId(initialSessionId);
      onClearInitialSession();
    }
  }, [initialSessionId, onClearInitialSession]);

  useEffect(() => {
    setExpandedStep(null);
  }, [selectedId]);

  useEffect(() => {
    let cancelled = false;
    setLoadingList(true);
    api
      .sessions(filter, includeSubagents, sort, 120)
      .then((list) => {
        if (cancelled) return;
        setLoadError("");
        setSessions(list);
        if (!selectedId && list.length > 0) {
          setSelectedId(list[0].conversation_id);
        }
      })
      .catch((e: unknown) => {
        if (!cancelled) setLoadError(e instanceof Error ? e.message : String(e));
      })
      .finally(() => {
        if (!cancelled) setLoadingList(false);
      });
    return () => {
      cancelled = true;
    };
  }, [filter, includeSubagents, sort, refreshKey]);

  useEffect(() => {
    if (!selectedId) {
      setDetail(null);
      setLoadingDetail(false);
      return;
    }
    let cancelled = false;
    setLoadingDetail(true);
    api
      .sessionDetail(selectedId)
      .then((res) => {
        if (cancelled) return;
        setLoadError("");
        setDetail(res);
      })
      .catch((e: unknown) => {
        if (!cancelled) setLoadError(e instanceof Error ? e.message : String(e));
      })
      .finally(() => {
        if (!cancelled) setLoadingDetail(false);
      });
    return () => {
      cancelled = true;
    };
  }, [selectedId, refreshKey]);

  const filteredSessions = useMemo(() => {
    const q = search.trim().toLowerCase();
    if (!q) return sessions;
    return sessions.filter((s) => {
      const role = formatAgentRole(s.agent_name).toLowerCase();
      return (
        s.title.toLowerCase().includes(q) ||
        s.project_name.toLowerCase().includes(q) ||
        s.primary_model.toLowerCase().includes(q) ||
        s.agent_name.toLowerCase().includes(q) ||
        role.includes(q) ||
        s.conversation_id.toLowerCase().includes(q)
      );
    });
  }, [sessions, search]);

  const telemetry = useMemo(() => {
    const reqs = detail?.requests ?? [];
    let peakContext = 0;
    const compactions: CompactionEvent[] = [];
    const compactionByStep = new Map<number, CompactionEvent>();

    for (let i = 0; i < reqs.length; i++) {
      const curr = reqs[i].context_tokens;
      if (curr > peakContext) peakContext = curr;
      if (i > 0) {
        const prev = reqs[i - 1].context_tokens;
        if (
          prev >= COMPACT_MIN_PREV_TOKENS &&
          curr > 0 &&
          curr <= prev * COMPACT_DROP_RATIO &&
          prev - curr >= COMPACT_MIN_DROP_TOKENS
        ) {
          const ev: CompactionEvent = {
            arrayIndex: i,
            stepIndex: reqs[i].step_index,
            beforeTokens: prev,
            afterTokens: curr,
          };
          compactions.push(ev);
          compactionByStep.set(reqs[i].step_index, ev);
        }
      }
    }

    return { peakContext, compactions, compactionByStep };
  }, [detail]);

  const sortedChildren = useMemo(() => {
    if (!detail?.children.length) return [];
    return [...detail.children].sort((a, b) => b.total_tokens - a.total_tokens);
  }, [detail]);

  const axisColor = dark ? "#9ca3af" : "#6b685f";
  const splitLine = dark ? "rgba(255,255,255,0.07)" : "rgba(34,33,30,0.08)";

  const contextCurveOption = useMemo(() => {
    const reqs = detail?.requests ?? [];
    const compactionPoints = telemetry.compactions.map((ev) => ({
      name: "自动压缩",
      coord: [ev.arrayIndex, ev.afterTokens],
      value: "压缩",
      itemStyle: { color: "#d97706" },
      label: { color: "#ffffff", fontSize: 10, fontWeight: 600 },
    }));

    return {
      tooltip: {
        trigger: "axis",
        backgroundColor: dark ? "#1e222b" : "#f8f7f3",
        borderColor: dark ? "rgba(255,255,255,0.12)" : "#d4d2c9",
        textStyle: { color: dark ? "#f3f4f6" : "#22211e", fontSize: 12 },
        extraCssText: "border-radius: 10px;",
        formatter: (params: unknown) => {
          const items = Array.isArray(params) ? params : [];
          if (items.length === 0) return "";
          const idx = Number((items[0] as { dataIndex?: number }).dataIndex ?? -1);
          const req = reqs[idx];
          if (!req) return "";
          const lines = [
            `<div style="font-weight:600;margin-bottom:4px">Step #${req.step_index}</div>`,
            `<div>上下文总量：<b>${fmtTokens(req.context_tokens)}</b></div>`,
            `<div>缓存命中：<b>${fmtTokens(req.cache_read_tokens)}</b> (${req.cache_hit_rate_pct.toFixed(0)}%)</div>`,
          ];
          const comp = telemetry.compactionByStep.get(req.step_index);
          if (comp) {
            lines.push(
              `<div style="margin-top:4px;color:#d97706;font-weight:600">触发压缩：${fmtTokens(
                comp.beforeTokens
              )} → ${fmtTokens(comp.afterTokens)}</div>`
            );
          }
          return lines.join("");
        },
      },
      legend: {
        top: 0,
        right: 0,
        textStyle: { color: axisColor, fontSize: 12 },
        icon: "roundRect",
        itemWidth: 10,
        itemHeight: 10,
      },
      grid: { left: 46, right: 14, top: 34, bottom: 24, containLabel: true },
      xAxis: {
        type: "category",
        data: reqs.map((r) => `#${r.step_index}`),
        axisLabel: { color: axisColor, fontSize: 11 },
        axisLine: { lineStyle: { color: splitLine } },
        axisTick: { show: false },
      },
      yAxis: {
        type: "value",
        splitLine: { lineStyle: { color: splitLine, type: "dashed" } },
        axisLabel: { color: axisColor, fontSize: 11, formatter: (v: number) => fmtTokens(v) },
      },
      series: [
        {
          name: "上下文总量",
          type: "line",
          smooth: 0.3,
          symbolSize: 5,
          lineStyle: { width: 2.2, color: "#2563eb" },
          itemStyle: { color: "#2563eb" },
          areaStyle: { color: "rgba(37,99,235,0.10)" },
          data: reqs.map((r) => r.context_tokens),
          markPoint:
            compactionPoints.length > 0
              ? {
                  symbol: "pin",
                  symbolSize: 38,
                  data: compactionPoints,
                }
              : undefined,
        },
        {
          name: "缓存命中",
          type: "line",
          smooth: 0.3,
          symbolSize: 4,
          lineStyle: { width: 1.8, color: "#10b981", type: "dashed" },
          itemStyle: { color: "#10b981" },
          data: reqs.map((r) => r.cache_read_tokens),
        },
      ],
    };
  }, [detail, telemetry, dark, axisColor, splitLine]);

  const parentTargetId = detail
    ? detail.session.parent_conversation_id ||
      (detail.session.root_conversation_id &&
      detail.session.root_conversation_id !== detail.session.conversation_id
        ? detail.session.root_conversation_id
        : "")
    : "";

  const isViewingSubagent = Boolean(parentTargetId);

  return (
    <div className="space-y-4">
      {loadError && (
        <div
          role="alert"
          className="rounded-xl border border-rose-200 bg-rose-50 px-4 py-3 text-sm text-rose-700 dark:border-rose-400/30 dark:bg-rose-500/10 dark:text-rose-300"
        >
          会话数据加载失败：{loadError}
        </div>
      )}

      <div
        className={
          listCollapsed
            ? "grid grid-cols-1 gap-5"
            : "grid grid-cols-1 gap-5 lg:grid-cols-[310px_minmax(0,1fr)] xl:grid-cols-[340px_minmax(0,1fr)]"
        }
      >
        {!listCollapsed && (
          <div className="card flex flex-col overflow-hidden lg:sticky lg:top-[84px] lg:h-[calc(100vh-108px)] lg:self-start">
            <div className="space-y-2.5 border-b border-zinc-200 px-3.5 py-3 dark:border-white/[0.08]">
              <div className="flex items-center gap-1.5">
                <div className="relative min-w-0 flex-1">
                  <Search className="pointer-events-none absolute left-2.5 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-zinc-400" />
                  <input
                    type="text"
                    value={search}
                    onChange={(e) => setSearch(e.target.value)}
                    placeholder="搜索标题、项目、模型或 ID…"
                    className="h-8 w-full rounded-md border border-zinc-200 bg-zinc-50/70 pl-8 pr-7 text-xs text-zinc-800 outline-none transition placeholder:text-zinc-400 focus:border-zinc-400 focus:bg-white dark:border-white/10 dark:bg-white/[0.04] dark:text-zinc-100 dark:focus:border-white/25 dark:focus:bg-[#1a1d24]"
                  />
                  {search && (
                    <button
                      type="button"
                      onClick={() => setSearch("")}
                      aria-label="清空搜索"
                      className="absolute right-2 top-1/2 -translate-y-1/2 text-zinc-400 hover:text-zinc-700 dark:hover:text-zinc-200"
                    >
                      <X className="h-3.5 w-3.5" />
                    </button>
                  )}
                </div>
                <button
                  type="button"
                  onClick={() => setListCollapsed(true)}
                  title="收起会话列表以全宽查看详情与报告"
                  aria-label="收起会话列表"
                  className="hidden h-8 w-8 shrink-0 items-center justify-center rounded-md border border-zinc-200 text-zinc-500 transition hover:bg-zinc-50 hover:text-zinc-900 lg:inline-flex dark:border-white/10 dark:text-zinc-400 dark:hover:bg-white/[0.05] dark:hover:text-zinc-100"
                >
                  <PanelLeftClose className="h-3.5 w-3.5" />
                </button>
              </div>

              <div className="flex items-center justify-between gap-2">
                <div className="inline-flex rounded-md border border-zinc-200 bg-zinc-50 p-0.5 dark:border-white/10 dark:bg-white/[0.03]">
                  <button
                    type="button"
                    onClick={() => setIncludeSubagents(true)}
                    title="仅展示你的主对话，后台子任务（调研/生图等）的消耗自动合并计入对应主对话"
                    className={`h-7 rounded px-2 text-xs font-medium transition ${
                      includeSubagents
                        ? "bg-white text-zinc-900 shadow-2xs dark:bg-white/12 dark:text-white"
                        : "text-zinc-500 hover:text-zinc-900 dark:text-zinc-400"
                    }`}
                  >
                    仅主会话
                  </button>
                  <button
                    type="button"
                    onClick={() => setIncludeSubagents(false)}
                    title="将主对话与后台子任务平铺展示"
                    className={`h-7 rounded px-2 text-xs font-medium transition ${
                      !includeSubagents
                        ? "bg-white text-zinc-900 shadow-2xs dark:bg-white/12 dark:text-white"
                        : "text-zinc-500 hover:text-zinc-900 dark:text-zinc-400"
                    }`}
                  >
                    全部展开
                  </button>
                </div>

                <div className="flex items-center gap-1.5">
                  {search.trim() !== "" && (
                    <span className="font-mono text-[11px] text-zinc-400 tabular-nums">
                      {filteredSessions.length}/{sessions.length}
                    </span>
                  )}
                  <select
                    value={sort}
                    onChange={(e) => setSort(e.target.value)}
                    className="h-8 rounded-md border border-zinc-200 bg-white px-2 text-xs font-medium text-zinc-700 outline-none dark:border-white/10 dark:bg-[#1e222b] dark:text-zinc-200"
                  >
                    <option value="recent">最近活跃</option>
                    <option value="cost">费用最高</option>
                    <option value="tokens">Token 最多</option>
                    <option value="requests">请求最多</option>
                  </select>
                </div>
              </div>
            </div>

            <div className="max-h-[60vh] min-h-0 flex-1 divide-y divide-zinc-100 overflow-y-auto lg:max-h-none dark:divide-white/[0.06]">
              {loadingList && sessions.length === 0 ? (
                <div className="py-14 text-center text-sm text-zinc-400">加载历史会话中...</div>
              ) : filteredSessions.length === 0 ? (
                <div className="px-4 py-14 text-center text-xs text-zinc-400">
                  {sessions.length === 0
                    ? "当前筛选条件下暂无历史会话"
                    : `没有匹配“${search.trim()}”的会话`}
                </div>
              ) : (
                filteredSessions.map((s) => {
                  const active = s.conversation_id === selectedId;
                  const isSubagent = Boolean(s.parent_conversation_id);
                  return (
                    <button
                      key={s.conversation_id}
                      onClick={() => setSelectedId(s.conversation_id)}
                      className={`w-full py-2.5 pr-3.5 text-left transition-colors ${
                        active
                          ? "border-l-[3px] border-l-blue-600 bg-blue-50/80 pl-[11px] dark:border-l-blue-400 dark:bg-blue-500/15"
                          : "pl-3.5 hover:bg-zinc-50 dark:hover:bg-white/[0.03]"
                      }`}
                    >
                      <div className="flex items-start justify-between gap-2">
                        <div className="min-w-0 flex-1">
                          <div className="flex items-center gap-1.5">
                            {isSubagent && (
                              <span className="shrink-0 rounded bg-amber-50 px-1.5 py-0.5 text-[10px] font-medium text-amber-700 dark:bg-amber-500/15 dark:text-amber-300">
                                {formatAgentRole(s.agent_name)}
                              </span>
                            )}
                            <span className="truncate text-[13px] font-semibold text-zinc-900 dark:text-zinc-100">
                              {s.title || "未命名会话"}
                            </span>
                          </div>
                          <div className="mt-1 flex items-center gap-1 text-[11px] text-zinc-500 dark:text-zinc-400">
                            <span className="max-w-[96px] shrink-0 truncate">{s.project_name}</span>
                            <span className="shrink-0">·</span>
                            <span className="min-w-0 truncate font-mono">{s.primary_model}</span>
                            {s.primary_model_variant && (
                              <span className="shrink-0">
                                <VariantBadge
                                  variant={s.primary_model_variant}
                                  modelVersion={s.primary_model_version}
                                />
                              </span>
                            )}
                          </div>
                        </div>
                        <div className="shrink-0 text-right font-mono tabular-nums">
                          <div className="text-[13px] font-bold text-zinc-900 dark:text-zinc-100">
                            {fmtUsd(s.estimated_cost_usd)}
                          </div>
                          <div className="text-[11px] text-zinc-500">{fmtTokens(s.total_tokens)}</div>
                        </div>
                      </div>
                      <div className="mt-1.5 flex items-center justify-between gap-2 font-mono text-[11px] text-zinc-400 tabular-nums">
                        <div className="flex min-w-0 items-center gap-1.5">
                          <span className="truncate">
                            {s.requests} 步 · 命中 {s.cache_hit_rate_pct.toFixed(0)}%
                          </span>
                          {s.subagent_count > 0 && (
                            <span
                              title={`本次对话期间自动委派了 ${s.subagent_count} 个后台子任务`}
                              className="inline-flex shrink-0 items-center gap-0.5 rounded bg-blue-50 px-1.5 py-0.5 font-sans text-[10px] font-medium text-blue-700 dark:bg-blue-500/15 dark:text-blue-300"
                            >
                              <GitBranch className="h-2.5 w-2.5" />
                              {s.subagent_count}
                            </span>
                          )}
                        </div>
                        <span className="shrink-0">{fmtTime(s.last_ts)}</span>
                      </div>
                    </button>
                  );
                })
              )}
            </div>
          </div>
        )}

        <div className="min-w-0 space-y-5">
          {listCollapsed && (
            <div className="flex items-center justify-between gap-2">
              <button
                type="button"
                onClick={() => setListCollapsed(false)}
                className="inline-flex items-center gap-1.5 rounded-lg border border-zinc-200 bg-white px-3 py-1.5 text-xs font-medium text-zinc-700 shadow-2xs transition hover:bg-zinc-50 dark:border-white/10 dark:bg-white/[0.04] dark:text-zinc-200 dark:hover:bg-white/[0.08]"
              >
                <PanelLeftOpen className="h-3.5 w-3.5" />
                展开会话列表 ({filteredSessions.length})
              </button>
            </div>
          )}
          {!detail ? (
            <div className="card flex h-72 items-center justify-center text-sm text-zinc-400">
              选择左侧任意会话，查看上下文变化曲线、自动压缩记录与逐请求明细
            </div>
          ) : (
            <>
              <div
                className={`card p-5 transition-opacity ${
                  loadingDetail ? "opacity-70" : "opacity-100"
                }`}
              >
                {isViewingSubagent && (
                  <div className="mb-3.5 flex flex-wrap items-center justify-between gap-2 rounded-lg border border-amber-200/80 bg-amber-50/70 px-3 py-2 text-xs text-amber-800 dark:border-amber-400/25 dark:bg-amber-500/10 dark:text-amber-300">
                    <div className="flex items-center gap-2">
                      <span className="rounded bg-amber-500/15 px-1.5 py-0.5 font-medium">
                        后台子任务 · {formatAgentRole(detail.session.agent_name)}
                      </span>
                      <span className="opacity-85">
                        该任务由主对话自动委派执行，仅展示其独立上下文与消耗
                      </span>
                    </div>
                    <button
                      type="button"
                      onClick={() => setSelectedId(parentTargetId)}
                      className="inline-flex items-center gap-1 rounded-md bg-white px-2.5 py-1 text-xs font-medium text-amber-900 shadow-2xs transition hover:bg-amber-100/60 dark:bg-white/10 dark:text-amber-200 dark:hover:bg-white/15"
                    >
                      <ArrowLeft className="h-3.5 w-3.5" />
                      返回所属主会话
                    </button>
                  </div>
                )}

                <div className="flex flex-wrap items-start justify-between gap-3 border-b border-zinc-100 pb-4 dark:border-white/[0.08]">
                  <div className="min-w-0 flex-1">
                    <div className="flex flex-wrap items-center gap-2 text-xs text-zinc-500">
                      <span>{detail.session.project_name}</span>
                      <span className="font-mono opacity-70">
                        {detail.session.conversation_id.slice(0, 12)}
                      </span>
                      {loadingDetail && (
                        <span className="inline-flex items-center gap-1 text-[11px] text-blue-600 dark:text-blue-400">
                          <Loader2 className="h-3 w-3 animate-spin" />
                          加载中…
                        </span>
                      )}
                      <button
                        type="button"
                        title="复制到终端可直接恢复并继续这场对话"
                        onClick={() => {
                          void copyText(`agy --resume ${detail.session.conversation_id}`).then(
                            (ok) => {
                              if (!ok) {
                                pushToast("error", "复制失败，请检查浏览器剪贴板权限");
                                return;
                              }
                              setCopiedResume(true);
                              pushToast("ok", "已复制恢复会话命令");
                              window.setTimeout(() => setCopiedResume(false), 1800);
                            }
                          );
                        }}
                        className="inline-flex h-7 items-center gap-1 rounded-md bg-blue-50 px-2.5 text-xs font-medium text-blue-700 transition hover:bg-blue-100 dark:bg-blue-500/15 dark:text-blue-300"
                      >
                        {copiedResume ? (
                          <>
                            <Check className="h-3.5 w-3.5 text-emerald-500" /> 已复制续聊命令
                          </>
                        ) : (
                          <>
                            <Copy className="h-3.5 w-3.5" /> 复制 agy --resume
                          </>
                        )}
                      </button>
                    </div>
                    <h2 className="mt-1.5 text-base font-bold text-zinc-900 dark:text-zinc-100">
                      {detail.session.title || "未命名会话"}
                    </h2>
                  </div>
                  <div className="shrink-0 text-right font-mono tabular-nums">
                    <div className="text-2xl font-bold text-zinc-900 dark:text-zinc-100">
                      {fmtUsd(detail.session.estimated_cost_usd)}
                    </div>
                    <div className="text-xs text-zinc-500">
                      {detail.session.requests} 步 · {fmtTokens(detail.session.total_tokens)}
                    </div>
                  </div>
                </div>

                <div className="mt-4 grid grid-cols-2 gap-2.5 sm:grid-cols-4">
                  <div className="card-muted px-3 py-2">
                    <div className="text-[11px] text-zinc-500 dark:text-zinc-400">峰值上下文</div>
                    <div className="mt-0.5 font-mono text-sm font-semibold tabular-nums text-zinc-900 dark:text-zinc-100">
                      {telemetry.peakContext > 0 ? fmtTokens(telemetry.peakContext) : "—"}
                    </div>
                  </div>
                  <div
                    className="card-muted px-3 py-2"
                    title={
                      telemetry.compactions.length > 0
                        ? telemetry.compactions
                            .map(
                              (c) =>
                                `Step #${c.stepIndex}: ${fmtTokens(c.beforeTokens)} → ${fmtTokens(
                                  c.afterTokens
                                )}`
                            )
                            .join("\n")
                        : "本会话上下文未出现大幅压缩回落"
                    }
                  >
                    <div className="text-[11px] text-zinc-500 dark:text-zinc-400">自动压缩</div>
                    <div
                      className={`mt-0.5 font-mono text-sm font-semibold tabular-nums ${
                        telemetry.compactions.length > 0
                          ? "text-amber-600 dark:text-amber-400"
                          : "text-zinc-900 dark:text-zinc-100"
                      }`}
                    >
                      {telemetry.compactions.length > 0
                        ? `${telemetry.compactions.length} 次`
                        : "未触发"}
                    </div>
                  </div>
                  <div className="card-muted px-3 py-2">
                    <div className="text-[11px] text-zinc-500 dark:text-zinc-400">缓存命中率</div>
                    <div className="mt-0.5 font-mono text-sm font-semibold tabular-nums text-emerald-600 dark:text-emerald-400">
                      {detail.session.cache_hit_rate_pct.toFixed(0)}%
                    </div>
                  </div>
                  <div className="card-muted px-3 py-2">
                    <div className="text-[11px] text-zinc-500 dark:text-zinc-400">步骤与子任务</div>
                    <div className="mt-0.5 font-mono text-sm font-semibold tabular-nums text-zinc-900 dark:text-zinc-100">
                      {detail.requests.length} 步
                      {detail.children.length > 0 && (
                        <span className="ml-1 text-xs font-normal text-blue-600 dark:text-blue-400">
                          · {detail.children.length} 子任务
                        </span>
                      )}
                    </div>
                  </div>
                </div>

                <div className="mt-4">
                  <div className="mb-1.5 flex items-center justify-between gap-2 text-xs">
                    <span className="font-semibold text-zinc-600 dark:text-zinc-300">
                      上下文占用与缓存命中曲线
                    </span>
                    {telemetry.compactions.length > 0 && (
                      <span className="text-[11px] text-amber-600 dark:text-amber-400">
                        橙色标记为检测到的自动压缩节点
                      </span>
                    )}
                  </div>
                  <EChart option={contextCurveOption} height={225} />
                </div>
              </div>

              <TokenAdvisorPanel
                mode="session"
                conversationId={detail.session.conversation_id}
                refreshKey={refreshKey}
                onOpenCompactConfig={onOpenCompactConfig}
              />

              {sortedChildren.length > 0 && (
                <div className="card p-4">
                  <div className="mb-2.5 flex flex-wrap items-baseline justify-between gap-2">
                    <div className="flex items-center gap-2 text-sm font-semibold text-zinc-900 dark:text-zinc-100">
                      <Layers className="h-4 w-4 text-blue-600 dark:text-blue-400" />
                      关联后台子任务 ({sortedChildren.length})
                    </div>
                    <span className="text-[11px] text-zinc-500 dark:text-zinc-400">
                      按 Token 消耗降序排列，点击可查看独立上下文
                    </span>
                  </div>
                  <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
                    {sortedChildren.map((ch) => (
                      <button
                        key={ch.conversation_id}
                        type="button"
                        onClick={() => setSelectedId(ch.conversation_id)}
                        className="card-muted group flex items-center justify-between gap-2 px-3 py-2.5 text-left text-xs transition hover:border-zinc-300 dark:hover:border-white/20"
                      >
                        <div className="min-w-0 flex-1">
                          <div className="flex items-center gap-1.5">
                            <span className="shrink-0 rounded bg-zinc-200/80 px-1.5 py-0.5 text-[10px] font-medium text-zinc-700 dark:bg-white/10 dark:text-zinc-200">
                              {formatAgentRole(ch.agent_name)}
                            </span>
                            {ch.primary_model_variant && (
                              <span className="shrink-0">
                                <VariantBadge
                                  variant={ch.primary_model_variant}
                                  modelVersion={ch.primary_model_version}
                                />
                              </span>
                            )}
                            <span className="truncate font-semibold text-zinc-900 dark:text-zinc-100">
                              {ch.title || "未命名子任务"}
                            </span>
                          </div>
                          <div className="mt-1 font-mono text-[11px] text-zinc-500 tabular-nums">
                            {ch.requests} 步 · {fmtTokens(ch.total_tokens)} · 命中{" "}
                            {ch.cache_hit_rate_pct.toFixed(0)}%
                          </div>
                        </div>
                        <div className="flex shrink-0 items-center gap-1.5">
                          <span className="font-mono font-semibold tabular-nums text-zinc-900 dark:text-zinc-100">
                            {fmtUsd(ch.estimated_cost_usd)}
                          </span>
                          <ChevronRight className="h-3.5 w-3.5 text-zinc-400 transition group-hover:translate-x-0.5 group-hover:text-zinc-700 dark:group-hover:text-zinc-200" />
                        </div>
                      </button>
                    ))}
                  </div>
                </div>
              )}

              <div className="card overflow-hidden">
                <div className="flex items-center justify-between border-b border-zinc-200 px-4 py-2.5 dark:border-white/[0.08]">
                  <span className="text-sm font-semibold text-zinc-900 dark:text-zinc-100">
                    逐请求步骤明细 ({detail.requests.length})
                  </span>
                  <span className="text-[11px] text-zinc-400">点击任意行展开工具与报错详情</span>
                </div>
                <div className="max-h-[380px] overflow-x-auto overflow-y-auto">
                  <table className="w-full text-left text-xs">
                    <thead className="sticky top-0 z-10 bg-zinc-50 text-zinc-500 dark:bg-[#1e222b] dark:text-zinc-400">
                      <tr className="border-b border-zinc-200 dark:border-white/[0.08]">
                        <th className="px-3 py-2">Step</th>
                        <th className="px-2.5 py-2">模型</th>
                        <th className="px-2.5 py-2 text-right">上下文</th>
                        <th className="px-2.5 py-2 text-right">输入</th>
                        <th className="px-2.5 py-2 text-right">缓存</th>
                        <th className="px-2.5 py-2 text-right">输出</th>
                        <th className="px-2.5 py-2 text-right">费用</th>
                        <th className="px-3 py-2">工具</th>
                      </tr>
                    </thead>
                    <tbody className="divide-y divide-zinc-100 font-mono tabular-nums dark:divide-white/[0.06]">
                      {detail.requests.map((r) => {
                        const isOpen = expandedStep === r.step_index;
                        const comp = telemetry.compactionByStep.get(r.step_index);
                        const hasError =
                          Boolean(r.error_text) || r.status.toUpperCase() === "ERROR";
                        return (
                          <Fragment key={r.step_index}>
                            <tr
                              tabIndex={0}
                              aria-expanded={isOpen}
                              onClick={() =>
                                setExpandedStep(isOpen ? null : r.step_index)
                              }
                              onKeyDown={(e) => {
                                if (e.key === "Enter" || e.key === " ") {
                                  e.preventDefault();
                                  setExpandedStep(isOpen ? null : r.step_index);
                                }
                              }}
                              className={`cursor-pointer transition-colors ${
                                isOpen
                                  ? "bg-blue-50/60 dark:bg-blue-500/10"
                                  : "hover:bg-zinc-50/80 dark:hover:bg-white/[0.025]"
                              }`}
                            >
                              <td className="whitespace-nowrap px-3 py-2 text-zinc-500">
                                <span className="inline-flex items-center gap-1">
                                  {isOpen ? (
                                    <ChevronDown className="h-3 w-3 text-zinc-400" />
                                  ) : (
                                    <ChevronRight className="h-3 w-3 text-zinc-400" />
                                  )}
                                  #{r.step_index}
                                  {hasError && (
                                    <AlertCircle className="h-3 w-3 text-rose-500" />
                                  )}
                                </span>
                              </td>
                              <td className="whitespace-nowrap px-2.5 py-2">
                                <div className="inline-flex items-center gap-1">
                                  <span className="text-zinc-800 dark:text-zinc-200">
                                    {r.model}
                                  </span>
                                  {r.model_variant && (
                                    <VariantBadge
                                      variant={r.model_variant}
                                      modelVersion={r.model_version}
                                    />
                                  )}
                                </div>
                              </td>
                              <td className="whitespace-nowrap px-2.5 py-2 text-right text-zinc-700 dark:text-zinc-300">
                                <span className="inline-flex items-center justify-end gap-1">
                                  {comp && (
                                    <span
                                      title={`自动压缩：${fmtTokens(
                                        comp.beforeTokens
                                      )} → ${fmtTokens(comp.afterTokens)}`}
                                      className="rounded bg-amber-100 px-1 py-0.5 font-sans text-[10px] font-medium text-amber-700 dark:bg-amber-500/20 dark:text-amber-300"
                                    >
                                      压缩
                                    </span>
                                  )}
                                  {fmtTokens(r.context_tokens)}
                                </span>
                              </td>
                              <td className="whitespace-nowrap px-2.5 py-2 text-right text-blue-600 dark:text-blue-400">
                                {fmtTokens(r.input_tokens)}
                              </td>
                              <td className="whitespace-nowrap px-2.5 py-2 text-right text-emerald-600 dark:text-emerald-400">
                                {fmtTokens(r.cache_read_tokens)}
                              </td>
                              <td className="whitespace-nowrap px-2.5 py-2 text-right text-amber-600 dark:text-amber-400">
                                {fmtTokens(r.output_tokens)}
                              </td>
                              <td className="whitespace-nowrap px-2.5 py-2 text-right font-semibold text-zinc-900 dark:text-zinc-100">
                                {fmtUsd(r.estimated_cost_usd)}
                              </td>
                              <td className="max-w-[140px] truncate px-3 py-2 font-sans text-zinc-500">
                                {r.tools.length > 0 ? r.tools.join(", ") : "—"}
                              </td>
                            </tr>

                            {isOpen && (
                              <tr className="bg-zinc-50/70 font-sans dark:bg-white/[0.02]">
                                <td colSpan={8} className="px-4 py-3 text-xs">
                                  <div className="space-y-2">
                                    <div className="flex flex-wrap items-center gap-x-4 gap-y-1 text-[11px] text-zinc-500 dark:text-zinc-400">
                                      <span>时间：{fmtTime(r.created_ts)}</span>
                                      <span>
                                        缓存命中率：{r.cache_hit_rate_pct.toFixed(1)}%
                                      </span>
                                      <span>
                                        上下文占用：{fmtTokens(r.context_tokens)}
                                      </span>
                                      {r.has_thinking && (
                                        <span className="rounded bg-zinc-200/80 px-1.5 py-0.5 text-[10px] font-medium text-zinc-700 dark:bg-white/10 dark:text-zinc-200">
                                          思考模式
                                        </span>
                                      )}
                                      {comp && (
                                        <span className="font-medium text-amber-600 dark:text-amber-400">
                                          自动压缩：{fmtTokens(comp.beforeTokens)} →{" "}
                                          {fmtTokens(comp.afterTokens)}
                                        </span>
                                      )}
                                    </div>

                                    {r.tools.length > 0 && (
                                      <div className="flex flex-wrap items-center gap-1.5">
                                        <span className="text-[11px] text-zinc-500">
                                          触发工具 ({r.tools.length})：
                                        </span>
                                        {r.tools.map((tool, i) => (
                                          <span
                                            key={`${tool}-${i}`}
                                            className="rounded bg-zinc-200/70 px-1.5 py-0.5 font-mono text-[11px] text-zinc-700 dark:bg-white/10 dark:text-zinc-200"
                                          >
                                            {tool}
                                          </span>
                                        ))}
                                      </div>
                                    )}

                                    {r.error_text && (
                                      <div className="rounded-md border border-rose-200 bg-rose-50 px-2.5 py-2 font-mono text-[11px] break-all text-rose-700 dark:border-rose-400/30 dark:bg-rose-500/10 dark:text-rose-300">
                                        {r.error_text}
                                      </div>
                                    )}
                                  </div>
                                </td>
                              </tr>
                            )}
                          </Fragment>
                        );
                      })}
                    </tbody>
                  </table>
                </div>
              </div>
            </>
          )}
        </div>
      </div>
    </div>
  );
}
