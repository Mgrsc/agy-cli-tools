import { ReactNode, useCallback, useEffect, useState } from "react";
import {
  AlertTriangle,
  ArrowUpRight,
  Bot,
  Check,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  Code2,
  Copy,
  FileText,
  History,
  Loader2,
  PowerOff,
  RefreshCw,
  ShieldCheck,
  SlidersHorizontal,
  Sparkles,
  Square,
  TrendingDown,
} from "lucide-react";
import {
  AdvisorDigest,
  AdvisorRecommendation,
  AdvisorReport,
  AdvisorRuntimeStatus,
  api,
  fmtRelativeTs,
  fmtTokens,
} from "../api";
import { copyText } from "../lib/clipboard";
import { pushToast } from "../lib/toast";
import { ModelCombobox } from "../views/agyconfig/ModelCombobox";

interface TokenAdvisorPanelProps {
  mode: "global" | "session";
  conversationId?: string;
  refreshKey?: number;
  onInspectSession?: (conversationId: string) => void;
  onOpenCompactConfig?: () => void;
}

const DAY_OPTIONS = [7, 14, 30] as const;
const EFFORT_OPTIONS: { value: "low" | "medium" | "high"; label: string }[] = [
  { value: "low", label: "Low（极省）" },
  { value: "medium", label: "Medium（推荐）" },
  { value: "high", label: "High（深度）" },
];
const COMPACT_STRATEGIES = new Set(["quota_saver", "balanced", "continuity"]);

function parseInlineEffort(model: string): "low" | "medium" | "high" | null {
  const low = model.trim().toLowerCase();
  if (low.endsWith("(low)")) return "low";
  if (low.endsWith("(medium)")) return "medium";
  if (low.endsWith("(high)")) return "high";
  return null;
}

function isDisallowedAdvisorModel(model: string): boolean {
  const low = model.trim().toLowerCase();
  return low.endsWith("(xhigh)") || low.endsWith("(max)");
}

function severityBadge(severity: string): string {
  if (severity === "high") {
    return "bg-rose-500/15 text-rose-700 dark:text-rose-300 border-rose-500/30";
  }
  if (severity === "medium") {
    return "bg-amber-500/15 text-amber-700 dark:text-amber-300 border-amber-500/30";
  }
  return "bg-zinc-500/10 text-zinc-600 dark:text-zinc-300 border-zinc-500/20";
}

function severityLabel(severity: string): string {
  if (severity === "high") return "高收益";
  if (severity === "medium") return "中收益";
  return "提示";
}

function severityAccentBar(severity: string): string {
  if (severity === "high") return "bg-rose-500/80";
  if (severity === "medium") return "bg-amber-500/80";
  return "bg-zinc-400/70 dark:bg-zinc-500/70";
}

function severityImpactText(severity: string): string {
  if (severity === "high") return "text-rose-700 dark:text-rose-300";
  if (severity === "medium") return "text-amber-700 dark:text-amber-300";
  return "text-zinc-700 dark:text-zinc-300";
}

function priorityBadge(priority: number): string {
  if (priority <= 2) {
    return "bg-rose-500/15 text-rose-700 dark:text-rose-300 border-rose-500/30";
  }
  if (priority <= 4) {
    return "bg-amber-500/15 text-amber-700 dark:text-amber-300 border-amber-500/30";
  }
  return "bg-zinc-500/10 text-zinc-600 dark:text-zinc-300 border-zinc-500/20";
}

function splitEvidenceSegments(evidence: string): string[] {
  return evidence
    .split(/[;；]+/)
    .map((s) => s.trim().replace(/[。.]$/, ""))
    .filter(Boolean);
}

function splitDetailSteps(detail: string): { lead: string; steps: string[] } {
  const match = detail.match(/(?:^|[\s。；;：:])1\)\s+/);
  if (!match || match.index === undefined) {
    return { lead: detail, steps: [] };
  }
  const offset = match.index + match[0].indexOf("1)");
  const lead = detail.slice(0, offset).trim().replace(/[：:]$/, "");
  const rest = detail.slice(offset);
  const parts = rest
    .split(/\s*(?=\d+\)\s+)/)
    .map((s) => s.replace(/^\d+\)\s*/, "").trim().replace(/[;；]$/, ""))
    .filter(Boolean);
  if (parts.length < 2) {
    return { lead: detail, steps: [] };
  }
  return { lead, steps: parts };
}

function renderInlineMarkdown(text: string): ReactNode[] {
  const nodes: ReactNode[] = [];
  const pattern = /(\*\*[^*]+\*\*|`[^`]+`)/g;
  let lastIndex = 0;
  let match: RegExpExecArray | null;
  let idx = 0;
  while ((match = pattern.exec(text)) !== null) {
    if (match.index > lastIndex) {
      nodes.push(text.slice(lastIndex, match.index));
    }
    const token = match[0];
    if (token.startsWith("**") && token.endsWith("**")) {
      nodes.push(
        <strong key={idx++} className="font-semibold text-zinc-900 dark:text-zinc-100">
          {token.slice(2, -2)}
        </strong>
      );
    } else if (token.startsWith("`") && token.endsWith("`")) {
      nodes.push(
        <code
          key={idx++}
          className="rounded bg-zinc-200/70 px-1 py-0.5 font-mono text-[11px] text-zinc-800 dark:bg-white/10 dark:text-zinc-200"
        >
          {token.slice(1, -1)}
        </code>
      );
    }
    lastIndex = pattern.lastIndex;
  }
  if (lastIndex < text.length) {
    nodes.push(text.slice(lastIndex));
  }
  return nodes;
}

function SimpleMarkdown({ content }: { content: string }) {
  const lines = content.replace(/\r\n/g, "\n").split("\n");
  const blocks: ReactNode[] = [];
  let listItems: { ordered: boolean; text: string }[] = [];
  let keyIdx = 0;

  const flushList = () => {
    if (listItems.length === 0) return;
    const isOrdered = listItems[0].ordered;
    const Tag = isOrdered ? "ol" : "ul";
    blocks.push(
      <Tag
        key={`list-${keyIdx++}`}
        className={`space-y-1 pl-5 text-xs leading-relaxed text-zinc-700 dark:text-zinc-300 ${
          isOrdered ? "list-decimal" : "list-disc"
        }`}
      >
        {listItems.map((item, i) => (
          <li key={i}>{renderInlineMarkdown(item.text)}</li>
        ))}
      </Tag>
    );
    listItems = [];
  };

  for (const rawLine of lines) {
    const line = rawLine.trim();
    if (!line) {
      flushList();
      continue;
    }
    const headingMatch = line.match(/^(#{1,3})\s+(.+)$/);
    if (headingMatch) {
      flushList();
      const level = headingMatch[1].length;
      const cls =
        level === 1
          ? "mt-3 text-sm font-semibold text-zinc-900 dark:text-zinc-100 first:mt-0"
          : level === 2
          ? "mt-2.5 text-[13px] font-semibold text-zinc-900 dark:text-zinc-100 first:mt-0"
          : "mt-2 text-xs font-semibold text-zinc-800 dark:text-zinc-200 first:mt-0";
      blocks.push(
        <div key={`h-${keyIdx++}`} className={cls}>
          {renderInlineMarkdown(headingMatch[2])}
        </div>
      );
      continue;
    }
    const ulMatch = line.match(/^[-*]\s+(.+)$/);
    if (ulMatch) {
      if (listItems.length > 0 && listItems[0].ordered) flushList();
      listItems.push({ ordered: false, text: ulMatch[1] });
      continue;
    }
    const olMatch = line.match(/^\d+\.\s+(.+)$/);
    if (olMatch) {
      if (listItems.length > 0 && !listItems[0].ordered) flushList();
      listItems.push({ ordered: true, text: olMatch[1] });
      continue;
    }
    flushList();
    blocks.push(
      <p key={`p-${keyIdx++}`} className="text-xs leading-relaxed text-zinc-700 dark:text-zinc-300">
        {renderInlineMarkdown(line)}
      </p>
    );
  }
  flushList();

  return <div className="space-y-2">{blocks}</div>;
}

function reportMatchesScope(
  report: AdvisorReport | null,
  mode: "global" | "session",
  conversationId?: string
): boolean {
  if (!report) return false;
  if (mode === "global") return report.scope.kind === "global";
  return (
    report.scope.kind === "session_tree" &&
    Boolean(conversationId) &&
    report.scope.root_conversation_id === conversationId
  );
}

export function TokenAdvisorPanel({
  mode,
  conversationId,
  refreshKey = 0,
  onInspectSession,
  onOpenCompactConfig,
}: TokenAdvisorPanelProps) {
  const [days, setDays] = useState<number>(14);
  const [digest, setDigest] = useState<AdvisorDigest | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");
  const [showRaw, setShowRaw] = useState(false);
  const [copiedJson, setCopiedJson] = useState(false);
  const [disablingMcp, setDisablingMcp] = useState<string | null>(null);

  const [runtime, setRuntime] = useState<AdvisorRuntimeStatus | null>(null);
  const [activeReport, setActiveReport] = useState<AdvisorReport | null>(null);
  const [effort, setEffort] = useState<"low" | "medium" | "high">("medium");
  const [selectedModel, setSelectedModel] = useState("");
  const [modelOptions, setModelOptions] = useState<string[]>([]);
  const [defaultModel, setDefaultModel] = useState("");
  const [confirmOpen, setConfirmOpen] = useState(false);
  const [startingAi, setStartingAi] = useState(false);
  const [actionMsg, setActionMsg] = useState("");
  const [applyingAction, setApplyingAction] = useState<string | null>(null);
  const [appliedActions, setAppliedActions] = useState<Record<string, boolean>>({});
  const [recErrors, setRecErrors] = useState<Record<string, string>>({});
  const [copiedKey, setCopiedKey] = useState<string | null>(null);
  const [showMarkdown, setShowMarkdown] = useState(false);
  const [reportCollapsed, setReportCollapsed] = useState(false);
  const [recFilter, setRecFilter] = useState<"all" | "actionable">("all");
  const [elapsedSec, setElapsedSec] = useState(0);

  const loadDigest = useCallback(async () => {
    if (mode === "session" && !conversationId) return;
    setLoading(true);
    setError("");
    try {
      const data = await api.advisorDigest(
        mode === "session" ? { conversation_id: conversationId, days } : { days }
      );
      setDigest(data);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setLoading(false);
    }
  }, [mode, conversationId, days]);

  const loadStatus = useCallback(async () => {
    try {
      const st = await api.advisorStatus();
      setRuntime(st);
      if (reportMatchesScope(st.latest_report, mode, digest?.scope.root_conversation_id ?? conversationId)) {
        setActiveReport((prev) =>
          prev && prev.id === st.latest_report?.id ? prev : st.latest_report
        );
      }
    } catch {
      setRuntime(null);
    }
  }, [mode, conversationId, digest?.scope.root_conversation_id]);

  useEffect(() => {
    void loadDigest();
  }, [loadDigest, refreshKey]);

  useEffect(() => {
    void loadStatus();
  }, [loadStatus, refreshKey]);

  useEffect(() => {
    let cancelled = false;
    api
      .agySettings()
      .then((res) => {
        if (cancelled) return;
        setModelOptions((res.options?.models ?? []).filter((m) => !isDisallowedAdvisorModel(m)));
        setDefaultModel(res.settings.model?.trim() || "");
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, []);

  useEffect(() => {
    if (!runtime?.running) {
      setElapsedSec(0);
      return;
    }
    const tick = () => {
      if (runtime.started_at) {
        setElapsedSec(Math.max(0, Math.floor(Date.now() / 1000) - runtime.started_at));
      }
    };
    tick();
    const timer = window.setInterval(tick, 1000);
    const poll = window.setInterval(() => {
      void loadStatus();
    }, 1500);
    return () => {
      window.clearInterval(timer);
      window.clearInterval(poll);
    };
  }, [runtime?.running, runtime?.started_at, loadStatus]);

  const handleDisableMcp = async (name: string) => {
    setDisablingMcp(name);
    setActionMsg("");
    try {
      await api.agySetMcpEnabled(name, false);
      const msg = `已禁用 MCP: ${name}`;
      setActionMsg(msg);
      pushToast("ok", msg);
      await loadDigest();
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e);
      setError(msg);
      pushToast("error", `禁用 MCP 失败：${msg}`);
    } finally {
      setDisablingMcp(null);
    }
  };

  const effectiveModel = selectedModel.trim() || defaultModel;
  const inlineEffort = parseInlineEffort(effectiveModel);
  const effectiveEffort = inlineEffort ?? effort;

  const handleRunAi = async () => {
    setStartingAi(true);
    setError("");
    setActionMsg("");
    try {
      await api.advisorAnalyze({
        conversation_id: mode === "session" ? conversationId : undefined,
        days: mode === "global" ? days : undefined,
        effort: effectiveEffort,
        model: selectedModel.trim() || undefined,
        authorized: true,
      });
      setConfirmOpen(false);
      await loadStatus();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setStartingAi(false);
    }
  };

  const handleCancelAi = async () => {
    try {
      await api.advisorCancel();
      await loadStatus();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  };

  useEffect(() => {
    setAppliedActions({});
    setRecErrors({});
  }, [activeReport?.id]);

  const handleSelectHistory = async (id: string) => {
    if (!id) return;
    try {
      const rep = await api.advisorReport(id);
      setActiveReport(rep);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  };

  const handleRecommendationAction = async (rec: AdvisorRecommendation, key: string) => {
    setActionMsg("");
    setError("");
    setRecErrors((prev) => {
      if (!(key in prev)) return prev;
      const next = { ...prev };
      delete next[key];
      return next;
    });
    if (rec.action_type === "disable_mcp" && rec.action_target) {
      setApplyingAction(key);
      try {
        await api.agySetMcpEnabled(rec.action_target, false);
        setAppliedActions((prev) => ({ ...prev, [key]: true }));
        const msg = `已一键禁用 MCP：${rec.action_target}`;
        setActionMsg(msg);
        pushToast("ok", msg);
        await loadDigest();
      } catch (e) {
        const msg = e instanceof Error ? e.message : String(e);
        setRecErrors((prev) => ({ ...prev, [key]: msg }));
        setError(msg);
        pushToast("error", `禁用 MCP 失败：${msg}`);
      } finally {
        setApplyingAction(null);
      }
      return;
    }

    if (
      rec.action_type === "apply_compact" &&
      rec.action_target &&
      COMPACT_STRATEGIES.has(rec.action_target)
    ) {
      setApplyingAction(key);
      try {
        await api.agyCompactApply(rec.action_target);
        setAppliedActions((prev) => ({ ...prev, [key]: true }));
        const msg = `已一键应用自动压缩策略：${rec.action_target}`;
        setActionMsg(msg);
        pushToast("ok", msg);
        await loadDigest();
      } catch (e) {
        const msg = e instanceof Error ? e.message : String(e);
        setRecErrors((prev) => ({ ...prev, [key]: msg }));
        setError(msg);
        pushToast("error", `应用压缩策略失败：${msg}`);
      } finally {
        setApplyingAction(null);
      }
      return;
    }

    const textToCopy = rec.copy_prompt || rec.detail;
    const ok = await copyText(textToCopy);
    if (ok) {
      setCopiedKey(key);
      pushToast("ok", rec.copy_prompt ? "已复制改造提示词" : "已复制建议内容");
      window.setTimeout(() => setCopiedKey(null), 1800);
    } else {
      setCopiedKey(null);
      const msg = "复制失败，请检查浏览器剪贴板权限";
      setRecErrors((prev) => ({ ...prev, [key]: msg }));
      setError(msg);
      pushToast("error", msg);
    }
  };

  const handleCopyDigest = async () => {
    if (!digest) return;
    const ok = await copyText(JSON.stringify(digest, null, 2));
    if (ok) {
      setCopiedJson(true);
      pushToast("ok", "已复制脱敏摘要 JSON");
      window.setTimeout(() => setCopiedJson(false), 1800);
    } else {
      setCopiedJson(false);
      const msg = "复制摘要失败，请检查浏览器剪贴板权限";
      setError(msg);
      pushToast("error", msg);
    }
  };

  const handleCopyMarkdown = async () => {
    if (!activeReport) return;
    const fallbackMd = [
      `# ${activeReport.result.headline}`,
      "",
      `预计可省：${activeReport.result.estimated_savings_pct}`,
      "",
      "## 核心根因",
      ...activeReport.result.root_causes.map(
        (c) => `- **${c.title}**（${severityLabel(c.severity)}）：${c.impact} ${c.evidence}`.trim()
      ),
      "",
      "## 可执行优化建议",
      ...activeReport.result.recommendations.map(
        (r) =>
          `${r.priority}. **[${r.category}] ${r.title}**（${r.expected_gain}）\n   ${r.detail}`
      ),
    ].join("\n");
    const content = activeReport.result.markdown_report?.trim() || fallbackMd;
    const ok = await copyText(content);
    if (ok) {
      setCopiedKey("markdown");
      pushToast("ok", "已复制完整分析报告");
      window.setTimeout(() => setCopiedKey(null), 1800);
    } else {
      setCopiedKey(null);
      const msg = "复制报告失败，请检查浏览器剪贴板权限";
      setError(msg);
      pushToast("error", msg);
    }
  };

  const idleMcps = digest?.mcp_utilization.filter((m) => m.idle_enabled) ?? [];
  const kbUsed = digest ? (digest.budget.serialized_bytes / 1024).toFixed(1) : "0.0";
  const kbMax = digest ? (digest.budget.max_bytes / 1024).toFixed(0) : "10";
  const scopeRootId = digest?.scope.root_conversation_id ?? conversationId;
  const scopedHistory = (runtime?.history ?? []).filter((h) =>
    mode === "global"
      ? h.scope.kind === "global"
      : h.scope.kind === "session_tree" && h.scope.root_conversation_id === scopeRootId
  );

  const rootCauses = activeReport?.result.root_causes ?? [];
  const rootCauseCounts = rootCauses.reduce(
    (acc, item) => {
      if (item.severity === "high") acc.high += 1;
      else if (item.severity === "medium") acc.medium += 1;
      else acc.low += 1;
      return acc;
    },
    { high: 0, medium: 0, low: 0 }
  );

  const allRecommendations = activeReport?.result.recommendations ?? [];
  const isOneClickRec = (rec: AdvisorRecommendation) =>
    (rec.action_type === "disable_mcp" && Boolean(rec.action_target)) ||
    (rec.action_type === "apply_compact" &&
      Boolean(rec.action_target && COMPACT_STRATEGIES.has(rec.action_target)));
  const actionableRecCount = allRecommendations.filter(isOneClickRec).length;
  const effectiveRecFilter = recFilter === "actionable" && actionableRecCount > 0 ? "actionable" : "all";
  const visibleRecommendations =
    effectiveRecFilter === "actionable"
      ? allRecommendations.filter(isOneClickRec)
      : allRecommendations;

  return (
    <div className="card @container p-5">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <div className="flex flex-wrap items-center gap-2">
            <Sparkles className="h-4 w-4 text-blue-600 dark:text-blue-400" />
            <h2 className="text-base font-semibold text-zinc-900 dark:text-zinc-100">
              {mode === "global" ? "Token 消耗诊断与 AI 优化建议" : "会话树消耗诊断（含全部子代理）"}
            </h2>
            <span className="rounded-full bg-emerald-500/12 px-2 py-0.5 text-[11px] font-medium text-emerald-700 dark:text-emerald-300">
              0 Token 预处理
            </span>
          </div>
          <p className="mt-1 text-xs text-zinc-500 dark:text-zinc-400">
            先由 Rust 压成 ≤{kbMax} KB 脱敏摘要包，再按需授权一次性只读 `agy -p` 输出结构化优化方案。
          </p>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          {mode === "global" && (
            <div className="inline-flex rounded-lg border border-zinc-200 p-0.5 text-xs dark:border-white/10">
              {DAY_OPTIONS.map((d) => (
                <button
                  key={d}
                  type="button"
                  onClick={() => setDays(d)}
                  className={`rounded-md px-2.5 py-1 font-medium transition ${
                    days === d
                      ? "bg-zinc-900 text-white dark:bg-zinc-100 dark:text-zinc-900"
                      : "text-zinc-600 hover:text-zinc-900 dark:text-zinc-400 dark:hover:text-zinc-100"
                  }`}
                >
                  近 {d} 天
                </button>
              ))}
            </div>
          )}

          <button
            type="button"
            onClick={() => void loadDigest()}
            disabled={loading}
            className="inline-flex items-center gap-1.5 rounded-lg border border-zinc-200 px-2.5 py-1.5 text-xs font-medium text-zinc-700 transition hover:bg-zinc-50 disabled:opacity-50 dark:border-white/10 dark:text-zinc-200 dark:hover:bg-white/[0.05]"
          >
            <RefreshCw className={`h-3.5 w-3.5 ${loading ? "animate-spin" : ""}`} />
            刷新
          </button>

          {runtime?.running ? (
            <button
              type="button"
              onClick={() => void handleCancelAi()}
              className="inline-flex items-center gap-1.5 rounded-lg border border-rose-500/40 bg-rose-500/10 px-3 py-1.5 text-xs font-medium text-rose-700 transition hover:bg-rose-500/20 dark:text-rose-300"
            >
              <Square className="h-3 w-3 fill-current" />
              中止 AI 分析 ({elapsedSec}s)
            </button>
          ) : (
            <button
              type="button"
              disabled={!runtime?.agy_available || !digest}
              onClick={() => setConfirmOpen((v) => !v)}
              title={
                runtime?.agy_available
                  ? "使用脱敏摘要包调用一次性只读 agy -p 分析"
                  : "本机未检测到 agy CLI，仅可使用 0-Token 确定性诊断"
              }
              className="inline-flex items-center gap-1.5 rounded-lg bg-blue-600 px-3 py-1.5 text-xs font-medium text-white transition hover:bg-blue-700 disabled:cursor-not-allowed disabled:opacity-50"
            >
              <Bot className="h-3.5 w-3.5" />
              {runtime?.agy_available ? "授权 AI 深度分析" : "未检测到 agy CLI"}
            </button>
          )}
        </div>
      </div>

      {confirmOpen && digest && !runtime?.running && (
        <div className="mt-3 rounded-xl border border-blue-500/30 bg-blue-500/[0.06] p-3.5 text-xs">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="font-semibold text-blue-900 dark:text-blue-200">
              确认授权调用本机 `agy -p` 运行一次性只读分析
            </div>
          </div>
          <div className="mt-2.5 grid grid-cols-1 gap-2.5 @xl:grid-cols-2">
            <div className={inlineEffort ? "@xl:col-span-2" : ""}>
              <div className="mb-1 text-[11px] font-medium text-zinc-600 dark:text-zinc-300">
                分析模型（已过滤 XHigh/Max，留空则跟随 agy 默认）
              </div>
              <ModelCombobox
                value={selectedModel}
                options={modelOptions}
                placeholder={defaultModel || "agy 默认"}
                onChange={setSelectedModel}
              />
            </div>
            {!inlineEffort && (
              <div>
                <div className="mb-1 text-[11px] font-medium text-zinc-600 dark:text-zinc-300">
                  推理档位（当前模型未内置档位，禁止 xhigh）
                </div>
                <select
                  value={effort}
                  onChange={(e) => setEffort(e.target.value as "low" | "medium" | "high")}
                  className="h-9 w-full rounded-lg border border-gray-200 bg-white px-2.5 text-xs text-gray-900 outline-none focus:border-blue-500 dark:border-white/10 dark:bg-[#16181d] dark:text-gray-100"
                >
                  {EFFORT_OPTIONS.map((opt) => (
                    <option key={opt.value} value={opt.value}>
                      {opt.label}
                    </option>
                  ))}
                </select>
              </div>
            )}
          </div>
          <ul className="mt-2.5 list-disc space-y-1 pl-4 text-zinc-600 dark:text-zinc-300">
            <li>
              本次调用模型：
              <strong className="font-mono">
                {selectedModel.trim() || (defaultModel ? `${defaultModel}（agy 默认）` : "agy 默认")}
              </strong>
              {!inlineEffort && (
                <>
                  ，档位 <strong className="font-mono">{effort}</strong>
                </>
              )}
              。
            </li>
            <li>
              仅发送下方预处理摘要包（<strong>{kbUsed} KB / ~{digest.budget.est_tokens} tokens</strong>），不包含任何对话原文、源码或密钥。
            </li>
            <li>
              强制附加 <code className="font-mono">--mode plan --sandbox --disable-slash-commands --settings &apos;&#123;&quot;mcpServers&quot;:&#123;&#125;&#125;&apos;</code>，临时清空重型 MCP，只读且不落盘。
            </li>
          </ul>
          <div className="mt-3 flex flex-wrap items-center gap-2">
            <button
              type="button"
              disabled={startingAi}
              onClick={() => void handleRunAi()}
              className="inline-flex items-center gap-1.5 rounded-lg bg-blue-600 px-3 py-1.5 text-xs font-medium text-white hover:bg-blue-700 disabled:opacity-50"
            >
              {startingAi && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
              确认授权并开始分析
            </button>
            <button
              type="button"
              onClick={() => setConfirmOpen(false)}
              className="rounded-lg border border-zinc-300 px-3 py-1.5 text-xs text-zinc-600 hover:bg-zinc-100 dark:border-white/15 dark:text-zinc-300 dark:hover:bg-white/[0.05]"
            >
              取消
            </button>
          </div>
        </div>
      )}

      {runtime?.running && (
        <div className="mt-3 flex items-center gap-2 rounded-lg border border-blue-500/30 bg-blue-500/10 px-3 py-2 text-xs text-blue-800 dark:text-blue-200">
          <Loader2 className="h-3.5 w-3.5 animate-spin shrink-0" />
          <span>
            正在运行一次性 `agy -p` 深度分析（范围：{runtime.running_scope ?? "-"}，已耗时 {elapsedSec}s）…
          </span>
        </div>
      )}

      {runtime?.last_error && !runtime.running && (
        <div className="mt-3 rounded-lg border border-amber-500/30 bg-amber-500/10 px-3 py-2 text-xs text-amber-800 dark:text-amber-300">
          上次 AI 分析未完成：{runtime.last_error}
        </div>
      )}

      {actionMsg && (
        <div className="mt-3 flex items-center gap-1.5 rounded-lg border border-emerald-500/30 bg-emerald-500/10 px-3 py-2 text-xs text-emerald-700 dark:text-emerald-300">
          <CheckCircle2 className="h-3.5 w-3.5 shrink-0" />
          {actionMsg}
        </div>
      )}

      {error && (
        <div className="mt-3 rounded-lg border border-rose-500/30 bg-rose-500/10 px-3 py-2 text-xs text-rose-700 dark:text-rose-300">
          操作失败：{error}
        </div>
      )}

      {digest && (
        <div className="mt-4 grid grid-cols-2 gap-2.5 @md:grid-cols-3 @4xl:grid-cols-5">
          <div className="card-muted px-3 py-2.5">
            <div className="text-[11px] text-zinc-500 dark:text-zinc-400">
              首轮固定前缀（中位 / P90）
            </div>
            <div className="mt-0.5 font-mono text-sm font-semibold tabular-nums text-zinc-900 whitespace-nowrap dark:text-zinc-100">
              {fmtTokens(digest.overview.first_turn_prefix_median)} /{" "}
              {fmtTokens(digest.overview.first_turn_prefix_p90)}
            </div>
          </div>
          <div className="card-muted px-3 py-2.5">
            <div className="text-[11px] text-zinc-500 dark:text-zinc-400">
              缓存冷启浪费（占比）
            </div>
            <div
              className={`mt-0.5 font-mono text-sm font-semibold tabular-nums whitespace-nowrap ${
                digest.cache_waste.share_of_input_pct >= 15
                  ? "text-amber-600 dark:text-amber-400"
                  : "text-zinc-900 dark:text-zinc-100"
              }`}
            >
              {fmtTokens(digest.cache_waste.wasted_input_tokens)} (
              {digest.cache_waste.share_of_input_pct.toFixed(1)}%)
            </div>
          </div>
          <div className="card-muted px-3 py-2.5">
            <div className="text-[11px] text-zinc-500 dark:text-zinc-400">
              高水位（≥150K）拖尾
            </div>
            <div className="mt-0.5 font-mono text-sm font-semibold tabular-nums text-zinc-900 whitespace-nowrap dark:text-zinc-100">
              {digest.overview.high_water_tokens_pct.toFixed(1)}% ·{" "}
              {digest.overview.high_water_requests} 次
            </div>
          </div>
          <div className="card-muted px-3 py-2.5">
            <div className="text-[11px] text-zinc-500 dark:text-zinc-400">
              闲置 MCP / 注入工具
            </div>
            <div
              className={`mt-0.5 font-mono text-sm font-semibold tabular-nums whitespace-nowrap ${
                digest.config.idle_mcp_tool_count >= 5
                  ? "text-rose-600 dark:text-rose-400"
                  : "text-emerald-600 dark:text-emerald-400"
              }`}
            >
              {digest.config.idle_mcp_count} 个 · {digest.config.idle_mcp_tool_count} 工具
            </div>
          </div>
          <div className="card-muted col-span-2 px-3 py-2.5 @md:col-span-2 @4xl:col-span-1">
            <div className="flex items-center justify-between gap-2 text-[11px] text-zinc-500 dark:text-zinc-400">
              <span className="truncate">当前自动压缩阈值</span>
              {onOpenCompactConfig && (
                <button
                  type="button"
                  onClick={onOpenCompactConfig}
                  className="inline-flex shrink-0 items-center gap-0.5 font-medium whitespace-nowrap text-blue-600 hover:underline dark:text-blue-400"
                >
                  去配置
                  <ArrowUpRight className="h-3 w-3" />
                </button>
              )}
            </div>
            {digest.config.compact ? (
              <>
                <div className="mt-0.5 flex flex-wrap items-baseline gap-x-1.5 font-mono text-sm font-semibold tabular-nums text-zinc-900 dark:text-zinc-100">
                  <span className="whitespace-nowrap">
                    {digest.config.compact.current_tokens
                      ? fmtTokens(digest.config.compact.current_tokens)
                      : "未覆盖"}
                  </span>
                  <span className="text-[11px] font-normal whitespace-nowrap text-zinc-500 dark:text-zinc-400">
                    推荐 {fmtTokens(digest.config.compact.recommended_balanced)}
                  </span>
                </div>
                <div className="mt-0.5 text-[10px] whitespace-nowrap text-zinc-500 dark:text-zinc-400">
                  自动调优：{digest.config.compact.auto_tune_enabled ? "已开启" : "未开启"}
                </div>
              </>
            ) : (
              <div className="mt-0.5 text-xs text-zinc-500 dark:text-zinc-400">暂无数据</div>
            )}
          </div>
        </div>
      )}

      {activeReport && (
        <div className="mt-4 overflow-hidden rounded-xl border border-blue-500/25 bg-blue-500/[0.025] dark:bg-blue-500/[0.04]">
          <div className="flex flex-wrap items-center justify-between gap-2 border-b border-blue-500/15 px-4 py-2.5">
            <div className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1">
              <span className="inline-flex items-center gap-1 rounded-md bg-blue-600 px-2 py-0.5 text-[11px] font-semibold text-white">
                <Sparkles className="h-3 w-3" />
                AI 深度报告
              </span>
              <span className="text-[11px] text-zinc-500 dark:text-zinc-400">
                {fmtRelativeTs(activeReport.created_at)}
                {activeReport.model ? ` · ${activeReport.model}` : ""}
                {` · effort: ${activeReport.effort}`}
                {` · ${(activeReport.duration_ms / 1000).toFixed(1)}s`}
                {` · 摘要 ~${activeReport.digest_est_tokens} tok`}
              </span>
            </div>

            <div className="flex shrink-0 flex-wrap items-center gap-1.5">
              {scopedHistory.length > 1 && (
                <div className="inline-flex items-center gap-1">
                  <History className="h-3.5 w-3.5 text-zinc-400" />
                  <select
                    value={activeReport.id}
                    onChange={(e) => void handleSelectHistory(e.target.value)}
                    className="rounded-md border border-zinc-200 bg-white px-2 py-1 text-[11px] text-zinc-700 dark:border-white/10 dark:bg-[#1e222b] dark:text-zinc-200"
                  >
                    {scopedHistory.map((h) => (
                      <option key={h.id} value={h.id}>
                        {fmtRelativeTs(h.created_at)} ({h.model ? `${h.model} / ` : ""}
                        {h.effort})
                      </option>
                    ))}
                  </select>
                </div>
              )}
              <button
                type="button"
                onClick={() => void handleCopyMarkdown()}
                className="inline-flex items-center gap-1 rounded-md border border-zinc-200 bg-white/70 px-2 py-1 text-[11px] font-medium text-zinc-600 transition hover:bg-white dark:border-white/10 dark:bg-white/[0.04] dark:text-zinc-300 dark:hover:bg-white/[0.08]"
              >
                {copiedKey === "markdown" ? (
                  <Check className="h-3 w-3 text-emerald-500" />
                ) : (
                  <Copy className="h-3 w-3" />
                )}
                {copiedKey === "markdown" ? "已复制" : "复制报告"}
              </button>
              {activeReport.result.markdown_report && (
                <button
                  type="button"
                  onClick={() => {
                    if (reportCollapsed) setReportCollapsed(false);
                    setShowMarkdown((v) => !v);
                  }}
                  className={`inline-flex items-center gap-1 rounded-md border px-2 py-1 text-[11px] font-medium transition ${
                    showMarkdown && !reportCollapsed
                      ? "border-blue-500/40 bg-blue-500/10 text-blue-700 dark:text-blue-300"
                      : "border-zinc-200 bg-white/70 text-zinc-600 hover:bg-white dark:border-white/10 dark:bg-white/[0.04] dark:text-zinc-300 dark:hover:bg-white/[0.08]"
                  }`}
                >
                  <FileText className="h-3 w-3" />
                  {showMarkdown && !reportCollapsed ? "收起全文" : "展开全文"}
                </button>
              )}
              <button
                type="button"
                onClick={() => setReportCollapsed((v) => !v)}
                className="inline-flex items-center gap-0.5 rounded-md border border-zinc-200 bg-white/70 px-2 py-1 text-[11px] font-medium text-zinc-600 transition hover:bg-white dark:border-white/10 dark:bg-white/[0.04] dark:text-zinc-300 dark:hover:bg-white/[0.08]"
              >
                {reportCollapsed ? (
                  <>
                    <ChevronRight className="h-3 w-3" />
                    展开
                  </>
                ) : (
                  <>
                    <ChevronDown className="h-3 w-3" />
                    收起
                  </>
                )}
              </button>
            </div>
          </div>

          <div className="space-y-4 p-4">
            <div className="flex flex-col gap-3 rounded-lg border border-zinc-200/80 bg-white/80 p-3.5 @xl:flex-row @xl:items-center dark:border-white/[0.08] dark:bg-white/[0.03]">
              <div className="flex shrink-0 flex-row items-baseline justify-between gap-2 rounded-lg border border-emerald-500/25 bg-emerald-500/10 px-3.5 py-2 @xl:min-w-[136px] @xl:flex-col @xl:items-start @xl:justify-center @xl:gap-0.5">
                <span className="text-[11px] font-medium text-emerald-700/90 dark:text-emerald-300/90">
                  预计可省
                </span>
                <span className="font-mono text-lg font-bold tracking-tight tabular-nums text-emerald-700 dark:text-emerald-300">
                  {activeReport.result.estimated_savings_pct}
                </span>
              </div>
              <p className="min-w-0 flex-1 text-sm font-semibold leading-relaxed text-zinc-900 dark:text-zinc-100">
                {activeReport.result.headline}
              </p>
            </div>

            {!reportCollapsed && (
              <>
                {rootCauses.length > 0 && (
                  <div className="space-y-2.5">
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <div className="text-xs font-semibold text-zinc-800 dark:text-zinc-200">
                        核心根因 ({rootCauses.length})
                      </div>
                      <div className="flex flex-wrap items-center gap-1.5 text-[11px]">
                        {rootCauseCounts.high > 0 && (
                          <span className="rounded-full border border-rose-500/30 bg-rose-500/10 px-2 py-0.5 font-medium text-rose-700 dark:text-rose-300">
                            高收益 {rootCauseCounts.high}
                          </span>
                        )}
                        {rootCauseCounts.medium > 0 && (
                          <span className="rounded-full border border-amber-500/30 bg-amber-500/10 px-2 py-0.5 font-medium text-amber-700 dark:text-amber-300">
                            中收益 {rootCauseCounts.medium}
                          </span>
                        )}
                        {rootCauseCounts.low > 0 && (
                          <span className="rounded-full border border-zinc-500/20 bg-zinc-500/10 px-2 py-0.5 font-medium text-zinc-600 dark:text-zinc-300">
                            提示 {rootCauseCounts.low}
                          </span>
                        )}
                      </div>
                    </div>

                    <div className="grid grid-cols-1 gap-2.5 @3xl:grid-cols-2">
                      {rootCauses.map((c, idx) => {
                        const evidenceItems = splitEvidenceSegments(c.evidence);
                        return (
                          <div
                            key={`${c.title}-${idx}`}
                            className="relative flex min-w-0 flex-col justify-between gap-2 overflow-hidden rounded-lg border border-zinc-200/80 bg-white/75 py-3 pr-3.5 pl-4 text-xs dark:border-white/[0.07] dark:bg-white/[0.025]"
                          >
                            <span
                              className={`absolute inset-y-0 left-0 w-[3px] ${severityAccentBar(
                                c.severity
                              )}`}
                            />
                            <div className="space-y-1.5">
                              <div className="flex items-start justify-between gap-2">
                                <span className="min-w-0 text-[13px] font-semibold leading-snug text-zinc-900 break-words dark:text-zinc-100">
                                  {c.title}
                                </span>
                                <span
                                  className={`shrink-0 rounded border px-1.5 py-0.5 text-[10px] font-medium ${severityBadge(
                                    c.severity
                                  )}`}
                                >
                                  {severityLabel(c.severity)}
                                </span>
                              </div>
                              {c.impact && (
                                <p
                                  className={`text-xs font-medium leading-relaxed break-words ${severityImpactText(
                                    c.severity
                                  )}`}
                                >
                                  {c.impact}
                                </p>
                              )}
                            </div>

                            {evidenceItems.length > 0 && (
                              <div className="border-t border-zinc-200/70 pt-2 dark:border-white/[0.06]">
                                {evidenceItems.length > 1 ? (
                                  <ul className="space-y-1 text-[11px] leading-relaxed text-zinc-600 dark:text-zinc-400">
                                    {evidenceItems.map((seg, segIdx) => (
                                      <li key={segIdx} className="flex items-start gap-1.5 break-words">
                                        <span className="mt-1.5 h-1 w-1 shrink-0 rounded-full bg-zinc-400/80 dark:bg-zinc-500" />
                                        <span className="min-w-0 tabular-nums">{seg}</span>
                                      </li>
                                    ))}
                                  </ul>
                                ) : (
                                  <p className="text-[11px] leading-relaxed text-zinc-600 break-words tabular-nums dark:text-zinc-400">
                                    {evidenceItems[0]}
                                  </p>
                                )}
                              </div>
                            )}
                          </div>
                        );
                      })}
                    </div>
                  </div>
                )}

                {allRecommendations.length > 0 && (
                  <div className="space-y-2.5 border-t border-blue-500/15 pt-4">
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <div className="text-xs font-semibold text-zinc-800 dark:text-zinc-200">
                        可执行优化建议 ({allRecommendations.length})
                      </div>
                      {actionableRecCount > 0 && actionableRecCount < allRecommendations.length && (
                        <div className="inline-flex rounded-lg border border-zinc-200 bg-white/60 p-0.5 text-[11px] dark:border-white/10 dark:bg-white/[0.03]">
                          <button
                            type="button"
                            onClick={() => setRecFilter("all")}
                            className={`rounded-md px-2 py-0.5 font-medium transition ${
                              effectiveRecFilter === "all"
                                ? "bg-zinc-900 text-white dark:bg-zinc-100 dark:text-zinc-900"
                                : "text-zinc-600 hover:text-zinc-900 dark:text-zinc-400 dark:hover:text-zinc-100"
                            }`}
                          >
                            全部 ({allRecommendations.length})
                          </button>
                          <button
                            type="button"
                            onClick={() => setRecFilter("actionable")}
                            className={`rounded-md px-2 py-0.5 font-medium transition ${
                              effectiveRecFilter === "actionable"
                                ? "bg-zinc-900 text-white dark:bg-zinc-100 dark:text-zinc-900"
                                : "text-zinc-600 hover:text-zinc-900 dark:text-zinc-400 dark:hover:text-zinc-100"
                            }`}
                          >
                            可一键执行 ({actionableRecCount})
                          </button>
                        </div>
                      )}
                    </div>

                    <div className="space-y-2.5">
                      {visibleRecommendations.map((rec, idx) => {
                        const key = `${rec.title}-${idx}`;
                        const canDisableMcp =
                          rec.action_type === "disable_mcp" && Boolean(rec.action_target);
                        const canApplyCompact =
                          rec.action_type === "apply_compact" &&
                          Boolean(rec.action_target && COMPACT_STRATEGIES.has(rec.action_target));
                        const canCopyPrompt = Boolean(rec.copy_prompt);
                        const mcpEntry = canDisableMcp
                          ? digest?.mcp_utilization.find((m) => m.name === rec.action_target)
                          : undefined;
                        const isMcpAlreadyDisabled = Boolean(
                          canDisableMcp && (appliedActions[key] || (mcpEntry && !mcpEntry.enabled))
                        );
                        const isCompactApplied = Boolean(
                          canApplyCompact &&
                            (appliedActions[key] ||
                              digest?.config.compact?.active_strategy === rec.action_target)
                        );
                        const recErr = recErrors[key];
                        const { lead, steps } = splitDetailSteps(rec.detail);

                        return (
                          <div
                            key={key}
                            className="flex flex-col gap-3 rounded-lg border border-zinc-200/80 bg-white/75 px-3.5 py-3 text-xs sm:flex-row sm:items-start sm:justify-between dark:border-white/[0.07] dark:bg-white/[0.025]"
                          >
                            <div className="min-w-0 flex-1 space-y-2">
                              <div className="flex flex-wrap items-center gap-1.5">
                                <span
                                  className={`rounded border px-1.5 py-0.5 font-mono text-[10px] font-semibold ${priorityBadge(
                                    rec.priority
                                  )}`}
                                >
                                  P{rec.priority}
                                </span>
                                <span className="rounded border border-zinc-200/80 bg-zinc-100/80 px-1.5 py-0.5 font-mono text-[10px] font-medium text-zinc-600 dark:border-white/10 dark:bg-white/[0.05] dark:text-zinc-300">
                                  {rec.category}
                                </span>
                                <span className="text-[13px] font-semibold leading-snug text-zinc-900 dark:text-zinc-100">
                                  {rec.title}
                                </span>
                              </div>

                              {rec.expected_gain && (
                                <div className="inline-flex max-w-full items-start gap-1.5 rounded-md bg-emerald-500/[0.08] px-2.5 py-1 text-[11px] font-medium leading-snug text-emerald-700 dark:bg-emerald-500/12 dark:text-emerald-300">
                                  <TrendingDown className="mt-0.5 h-3 w-3 shrink-0" />
                                  <span className="break-words">{rec.expected_gain}</span>
                                </div>
                              )}

                              <div className="space-y-1.5 leading-relaxed text-zinc-600 dark:text-zinc-400">
                                {lead && <p className="break-words">{lead}</p>}
                                {steps.length > 0 && (
                                  <ol className="list-decimal space-y-1 pl-4 text-zinc-600 dark:text-zinc-400">
                                    {steps.map((step, sIdx) => (
                                      <li key={sIdx} className="break-words">
                                        {step}
                                      </li>
                                    ))}
                                  </ol>
                                )}
                              </div>
                            </div>

                            <div className="flex shrink-0 flex-col items-stretch gap-1 sm:w-40 sm:items-end sm:pt-0.5">
                              {canDisableMcp ? (
                                isMcpAlreadyDisabled ? (
                                  <span className="inline-flex w-full items-center justify-center gap-1.5 rounded-md border border-emerald-500/30 bg-emerald-500/10 px-2.5 py-1.5 text-[11px] font-medium text-emerald-700 sm:w-auto dark:text-emerald-300">
                                    <Check className="h-3 w-3" />
                                    已禁用 {rec.action_target}
                                  </span>
                                ) : (
                                  <button
                                    type="button"
                                    disabled={applyingAction === key}
                                    onClick={() => void handleRecommendationAction(rec, key)}
                                    className="inline-flex w-full items-center justify-center gap-1.5 rounded-md border border-rose-500/35 bg-rose-500/10 px-2.5 py-1.5 text-[11px] font-medium text-rose-700 transition hover:bg-rose-500/20 disabled:opacity-50 sm:w-auto dark:text-rose-300"
                                  >
                                    {applyingAction === key ? (
                                      <Loader2 className="h-3 w-3 animate-spin" />
                                    ) : (
                                      <PowerOff className="h-3 w-3" />
                                    )}
                                    {applyingAction === key
                                      ? "禁用中…"
                                      : `禁用 ${rec.action_target}`}
                                  </button>
                                )
                              ) : canApplyCompact ? (
                                isCompactApplied ? (
                                  <span className="inline-flex w-full items-center justify-center gap-1.5 rounded-md border border-emerald-500/30 bg-emerald-500/10 px-2.5 py-1.5 text-[11px] font-medium text-emerald-700 sm:w-auto dark:text-emerald-300">
                                    <Check className="h-3 w-3" />
                                    已应用 {rec.action_target}
                                  </span>
                                ) : (
                                  <button
                                    type="button"
                                    disabled={applyingAction === key}
                                    onClick={() => void handleRecommendationAction(rec, key)}
                                    className="inline-flex w-full items-center justify-center gap-1.5 rounded-md border border-blue-500/35 bg-blue-500/10 px-2.5 py-1.5 text-[11px] font-medium text-blue-700 transition hover:bg-blue-500/20 disabled:opacity-50 sm:w-auto dark:text-blue-300"
                                  >
                                    {applyingAction === key ? (
                                      <Loader2 className="h-3 w-3 animate-spin" />
                                    ) : (
                                      <SlidersHorizontal className="h-3 w-3" />
                                    )}
                                    {applyingAction === key
                                      ? "应用中…"
                                      : `应用 ${rec.action_target}`}
                                  </button>
                                )
                              ) : (
                                <button
                                  type="button"
                                  onClick={() => void handleRecommendationAction(rec, key)}
                                  className="inline-flex w-full items-center justify-center gap-1.5 rounded-md border border-zinc-300/90 bg-white/60 px-2.5 py-1.5 text-[11px] font-medium text-zinc-700 transition hover:bg-zinc-100 sm:w-auto dark:border-white/15 dark:bg-white/[0.03] dark:text-zinc-200 dark:hover:bg-white/[0.08]"
                                >
                                  {copiedKey === key ? (
                                    <Check className="h-3 w-3 text-emerald-500" />
                                  ) : (
                                    <Copy className="h-3 w-3" />
                                  )}
                                  {copiedKey === key
                                    ? "已复制"
                                    : canCopyPrompt
                                    ? "复制改造提示词"
                                    : "复制建议"}
                                </button>
                              )}
                              {recErr && (
                                <span className="text-[10px] leading-snug text-rose-600 sm:text-right dark:text-rose-400">
                                  {recErr}
                                </span>
                              )}
                            </div>
                          </div>
                        );
                      })}
                    </div>
                  </div>
                )}

                {showMarkdown && activeReport.result.markdown_report && (
                  <div className="border-t border-blue-500/15 pt-4">
                    <div className="mb-2 text-xs font-semibold text-zinc-800 dark:text-zinc-200">
                      完整分析正文
                    </div>
                    <div className="max-h-[480px] overflow-auto rounded-lg border border-zinc-200/80 bg-white p-4 dark:border-white/10 dark:bg-zinc-950/80">
                      <SimpleMarkdown content={activeReport.result.markdown_report} />
                    </div>
                  </div>
                )}
              </>
            )}
          </div>
        </div>
      )}

      {digest && (
        <div className="mt-4 space-y-4">

          {digest.findings.length > 0 ? (
            <div className="space-y-2">
              <div className="text-xs font-semibold text-zinc-600 dark:text-zinc-300">
                自动检测到的优化项 ({digest.findings.length})
              </div>
              <div className="grid grid-cols-1 gap-2 @3xl:grid-cols-2">
                {digest.findings.map((f) => (
                  <div
                    key={f.id}
                    className="card-muted flex flex-col justify-between gap-1.5 px-3.5 py-2.5"
                  >
                    <div className="flex items-start justify-between gap-2">
                      <div className="flex items-center gap-1.5 text-xs font-semibold text-zinc-900 dark:text-zinc-100">
                        <AlertTriangle className="h-3.5 w-3.5 shrink-0 text-amber-500" />
                        <span>{f.title}</span>
                      </div>
                      <span
                        className={`shrink-0 rounded border px-1.5 py-0.5 text-[10px] font-medium ${severityBadge(
                          f.severity
                        )}`}
                      >
                        {severityLabel(f.severity)}
                      </span>
                    </div>
                    <p className="text-xs leading-relaxed text-zinc-600 dark:text-zinc-400">
                      {f.detail}
                    </p>
                    <div className="flex items-center justify-between gap-2 font-mono text-[11px] text-zinc-500 dark:text-zinc-400">
                      <span>{f.metric}</span>
                      {f.id === "compact_threshold_drift" && onOpenCompactConfig && (
                        <button
                          type="button"
                          onClick={onOpenCompactConfig}
                          className="inline-flex shrink-0 items-center gap-0.5 font-sans font-medium text-blue-600 hover:underline dark:text-blue-400"
                        >
                          前往自动压缩配置
                          <ArrowUpRight className="h-3 w-3" />
                        </button>
                      )}
                    </div>
                  </div>
                ))}
              </div>
            </div>
          ) : (
            <div className="card-muted flex items-center gap-2 px-3.5 py-2.5 text-xs text-emerald-700 dark:text-emerald-300">
              <CheckCircle2 className="h-4 w-4 shrink-0" />
              当前窗口内未触发高消耗异常阈值，配置与上下文水位整体健康。
            </div>
          )}

          {mode === "session" && digest.phase_blocks.length > 0 && (
            <div className="space-y-1.5">
              <div className="text-xs font-semibold text-zinc-600 dark:text-zinc-300">
                阶段折叠拆解（{digest.overview.root_sessions} 主会话 +{" "}
                {digest.overview.subagent_sessions} 子代理，合计 {digest.overview.requests} 次请求）
              </div>
              <div className="overflow-x-auto rounded-lg border border-zinc-200 dark:border-white/[0.08]">
                <table className="w-full text-left text-xs">
                  <thead className="bg-zinc-50 text-zinc-500 dark:bg-white/[0.03] dark:text-zinc-400">
                    <tr>
                      <th className="px-3 py-1.5">阶段</th>
                      <th className="px-2.5 py-1.5">模型档位</th>
                      <th className="px-2.5 py-1.5 text-right">请求</th>
                      <th className="px-2.5 py-1.5 text-right">非缓存输入</th>
                      <th className="px-2.5 py-1.5 text-right">缓存读</th>
                      <th className="px-2.5 py-1.5 text-right">输出</th>
                      <th className="px-2.5 py-1.5 text-right">总 Tokens</th>
                      <th className="px-3 py-1.5 text-right">5h 扣减</th>
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-zinc-100 font-mono tabular-nums dark:divide-white/[0.06]">
                    {digest.phase_blocks.map((p, idx) => (
                      <tr key={`${p.label}-${idx}`}>
                        <td className="px-3 py-1.5 font-sans font-medium text-zinc-800 dark:text-zinc-200">
                          {p.label}
                        </td>
                        <td className="px-2.5 py-1.5 text-zinc-600 dark:text-zinc-300">
                          {p.model_variant}
                        </td>
                        <td className="px-2.5 py-1.5 text-right">{p.requests}</td>
                        <td className="px-2.5 py-1.5 text-right">{fmtTokens(p.input_tokens)}</td>
                        <td className="px-2.5 py-1.5 text-right">
                          {fmtTokens(p.cache_read_tokens)}
                        </td>
                        <td className="px-2.5 py-1.5 text-right">{fmtTokens(p.output_tokens)}</td>
                        <td className="px-2.5 py-1.5 text-right font-semibold">
                          {fmtTokens(p.total_tokens)}
                        </td>
                        <td className="px-3 py-1.5 text-right text-amber-600 dark:text-amber-400">
                          {p.quota_5h_drop_pct !== null ? `-${p.quota_5h_drop_pct.toFixed(1)}%` : "-"}
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            </div>
          )}

          <div className="grid grid-cols-1 gap-3 @3xl:grid-cols-2">
            {idleMcps.length > 0 && (
              <div className="card-muted p-3">
                <div className="mb-2 flex items-center justify-between text-xs">
                  <span className="font-semibold text-zinc-800 dark:text-zinc-200">
                    闲置已启用 MCP（0 调用）
                  </span>
                  <span className="text-[11px] text-zinc-500">可一键禁用以瘦身系统前缀</span>
                </div>
                <div className="space-y-1.5">
                  {idleMcps.slice(0, 6).map((m) => (
                    <div
                      key={m.name}
                      className="flex items-center justify-between gap-2 rounded-md bg-white/70 px-2.5 py-1.5 text-xs dark:bg-white/[0.03]"
                    >
                      <div className="min-w-0">
                        <span className="font-mono font-medium text-zinc-900 dark:text-zinc-100">
                          {m.name}
                        </span>
                        <span className="ml-2 text-[11px] text-zinc-500">
                          {m.tool_count} 个工具声明
                        </span>
                      </div>
                      <button
                        type="button"
                        disabled={disablingMcp === m.name}
                        onClick={() => void handleDisableMcp(m.name)}
                        className="inline-flex shrink-0 items-center gap-1 rounded border border-rose-500/30 bg-rose-500/10 px-2 py-0.5 text-[11px] font-medium text-rose-700 transition hover:bg-rose-500/20 disabled:opacity-50 dark:text-rose-300"
                      >
                        <PowerOff className="h-3 w-3" />
                        {disablingMcp === m.name ? "禁用中…" : "一键禁用"}
                      </button>
                    </div>
                  ))}
                </div>
              </div>
            )}

            {digest.repeated_reads.length > 0 && (
              <div className="card-muted p-3">
                <div className="mb-2 flex items-center justify-between text-xs">
                  <span className="font-semibold text-zinc-800 dark:text-zinc-200">
                    重复读盘热点 Top {digest.repeated_reads.length}
                  </span>
                  {digest.config.context_mode_max_read_bytes !== null && (
                    <span className="font-mono text-[11px] text-zinc-500">
                      maxReadBytes: {digest.config.context_mode_max_read_bytes}B
                    </span>
                  )}
                </div>
                <div className="space-y-1.5">
                  {digest.repeated_reads.slice(0, 6).map((r) => (
                    <div key={r.path} className="flex items-center justify-between gap-2 text-xs">
                      <span className="truncate font-mono text-zinc-700 dark:text-zinc-300">
                        {r.path}
                      </span>
                      <span className="shrink-0 font-mono text-[11px] tabular-nums text-zinc-500">
                        {r.read_count} 次 · {r.distinct_conversations} 会话
                        {(r.root_reads ?? 0) > 0 || (r.subagent_reads ?? 0) > 0
                          ? `（主 ${r.root_reads ?? 0}/子 ${r.subagent_reads ?? 0}）`
                          : ""}
                        {r.avg_line_span !== null ? ` · 均 ${r.avg_line_span} 行` : ""}
                      </span>
                    </div>
                  ))}
                </div>
              </div>
            )}
          </div>

          {mode === "global" && digest.session_trees.length > 0 && (
            <div className="space-y-1.5">
              <div className="text-xs font-semibold text-zinc-600 dark:text-zinc-300">
                高消耗会话树 Top {digest.session_trees.length}（已合并子代理）
              </div>
              <div className="grid grid-cols-1 gap-2 @lg:grid-cols-2 @3xl:grid-cols-3">
                {digest.session_trees.map((t) => (
                  <button
                    key={t.root_conversation_id}
                    type="button"
                    onClick={() => onInspectSession?.(t.root_conversation_id)}
                    className="card-muted group flex flex-col justify-between gap-1.5 px-3 py-2.5 text-left transition hover:border-blue-500/40"
                  >
                    <div className="flex items-center justify-between gap-2">
                      <span className="truncate text-xs font-semibold text-zinc-900 group-hover:text-blue-600 dark:text-zinc-100 dark:group-hover:text-blue-400">
                        {t.title}
                      </span>
                      <span className="shrink-0 font-mono text-xs font-bold tabular-nums text-zinc-900 dark:text-zinc-100">
                        {fmtTokens(t.total_tokens)}
                      </span>
                    </div>
                    <div className="font-mono text-[11px] tabular-nums text-zinc-500">
                      {t.requests} 次 · {t.subagent_count} 子代理 · 命中{" "}
                      {t.cache_hit_rate_pct.toFixed(0)}%
                    </div>
                  </button>
                ))}
              </div>
            </div>
          )}

          <div className="flex flex-wrap items-center justify-between gap-2 border-t border-zinc-200/80 pt-3 text-xs dark:border-white/[0.08]">
            <div className="flex flex-wrap items-center gap-2 text-zinc-500 dark:text-zinc-400">
              <ShieldCheck className="h-3.5 w-3.5 text-emerald-600 dark:text-emerald-400" />
              <span>
                预处理摘要包：
                <strong className="font-mono text-zinc-800 dark:text-zinc-200">
                  {kbUsed} / {kbMax} KB
                </strong>
                （预估{" "}
                <strong className="font-mono text-zinc-800 dark:text-zinc-200">
                  ~{digest.budget.est_tokens} tokens
                </strong>
                ，0 条对话原文）
              </span>
              {digest.budget.truncated && (
                <span className="rounded bg-amber-500/15 px-1.5 py-0.5 text-[10px] text-amber-700 dark:text-amber-300">
                  已按预算裁剪 {digest.budget.omitted_items} 项低优明细
                </span>
              )}
            </div>

            <div className="flex items-center gap-2">
              <button
                type="button"
                onClick={() => void handleCopyDigest()}
                className="inline-flex items-center gap-1 rounded-md border border-zinc-200 px-2 py-1 text-[11px] text-zinc-600 transition hover:bg-zinc-50 dark:border-white/10 dark:text-zinc-300 dark:hover:bg-white/[0.05]"
              >
                {copiedJson ? (
                  <Check className="h-3 w-3 text-emerald-500" />
                ) : (
                  <Copy className="h-3 w-3" />
                )}
                {copiedJson ? "已复制 JSON" : "复制摘要 JSON"}
              </button>
              <button
                type="button"
                onClick={() => setShowRaw((v) => !v)}
                className="inline-flex items-center gap-1 rounded-md border border-zinc-200 px-2 py-1 text-[11px] text-zinc-600 transition hover:bg-zinc-50 dark:border-white/10 dark:text-zinc-300 dark:hover:bg-white/[0.05]"
              >
                <Code2 className="h-3 w-3" />
                {showRaw ? (
                  <ChevronDown className="h-3 w-3" />
                ) : (
                  <ChevronRight className="h-3 w-3" />
                )}
                预览摘要包
              </button>
            </div>
          </div>

          {showRaw && (
            <pre className="max-h-72 overflow-auto rounded-lg border border-zinc-200 bg-zinc-950 p-3 font-mono text-[11px] leading-relaxed text-zinc-200 dark:border-white/10">
              {JSON.stringify(digest, null, 2)}
            </pre>
          )}
        </div>
      )}
    </div>
  );
}
