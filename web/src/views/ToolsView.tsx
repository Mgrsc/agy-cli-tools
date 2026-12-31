import { useEffect, useMemo, useState } from "react";
import {
  AlertTriangle,
  CheckCircle2,
  ExternalLink,
  Search,
  Wrench,
  X,
} from "lucide-react";
import { FilterState, ToolCallItem, ToolRow, api, fmtTime } from "../api";

interface ToolsViewProps {
  filter: FilterState;
  refreshKey: number;
  onInspectSession: (conversationId: string) => void;
}

type SortKey = "calls" | "errors" | "error_rate";
type ToolCategory = "files" | "shell" | "search" | "agent" | "mcp" | "other";

interface ToolMeta {
  label: string;
  category: ToolCategory;
  desc: string;
}

const TOOL_FETCH_LIMIT = 100;
const CALLS_FETCH_LIMIT = 40;
const MIN_CALLS_FOR_RATE_RANK = 5;
const ERROR_RATE_WARN_PCT = 5;
const ERROR_RATE_DANGER_PCT = 20;

const SORT_OPTIONS: Array<[SortKey, string]> = [
  ["calls", "按调用"],
  ["errors", "按失败"],
  ["error_rate", "按失败率"],
];

const CATEGORY_ORDER: ToolCategory[] = ["files", "shell", "search", "agent", "mcp", "other"];

const CATEGORY_META: Record<
  ToolCategory,
  { label: string; dot: string; bar: string; badge: string }
> = {
  files: {
    label: "文件读写",
    dot: "bg-blue-500",
    bar: "bg-blue-500",
    badge: "bg-blue-50 text-blue-700 dark:bg-blue-500/15 dark:text-blue-300",
  },
  shell: {
    label: "终端执行",
    dot: "bg-emerald-500",
    bar: "bg-emerald-500",
    badge: "bg-emerald-50 text-emerald-700 dark:bg-emerald-500/15 dark:text-emerald-300",
  },
  search: {
    label: "检索联网",
    dot: "bg-amber-500",
    bar: "bg-amber-500",
    badge: "bg-amber-50 text-amber-700 dark:bg-amber-500/15 dark:text-amber-300",
  },
  agent: {
    label: "协作编排",
    dot: "bg-violet-500",
    bar: "bg-violet-500",
    badge: "bg-violet-50 text-violet-700 dark:bg-violet-500/15 dark:text-violet-300",
  },
  mcp: {
    label: "MCP 与图像",
    dot: "bg-rose-500",
    bar: "bg-rose-500",
    badge: "bg-rose-50 text-rose-700 dark:bg-rose-500/15 dark:text-rose-300",
  },
  other: {
    label: "其他工具",
    dot: "bg-zinc-400",
    bar: "bg-zinc-400",
    badge: "bg-zinc-100 text-zinc-600 dark:bg-white/10 dark:text-zinc-300",
  },
};

const TOOL_CATALOG: Record<string, ToolMeta> = {
  read_file: {
    label: "读取文件",
    category: "files",
    desc: "读取代码、文档、图片或音视频内容",
  },
  view_file: {
    label: "查看文件（旧）",
    category: "files",
    desc: "读取工作区文件片段（历史工具名）",
  },
  edit_file: {
    label: "编辑文件",
    category: "files",
    desc: "按目标文本精确替换修改已有文件",
  },
  replace_file_content: {
    label: "替换片段（旧）",
    category: "files",
    desc: "局部替换文件内容（历史工具名）",
  },
  multi_replace_file_content: {
    label: "批量替换（旧）",
    category: "files",
    desc: "单次修改文件内多处代码片段",
  },
  write_file: {
    label: "写入文件",
    category: "files",
    desc: "创建、覆盖或追加写入文件内容",
  },
  write_to_file: {
    label: "写入文件（旧）",
    category: "files",
    desc: "创建或覆盖文件（历史工具名）",
  },
  list_dir: {
    label: "列出目录",
    category: "files",
    desc: "查看目录下的子目录与文件列表",
  },
  run_command: {
    label: "执行命令",
    category: "shell",
    desc: "在工作区 Shell 中运行构建、测试、Git 或诊断命令",
  },
  manage_task: {
    label: "管理后台任务",
    category: "shell",
    desc: "查看、发送输入或终止后台运行中的任务",
  },
  schedule: {
    label: "定时调度",
    category: "shell",
    desc: "创建一次性定时器或周期性 Cron 提醒",
  },
  grep_search: {
    label: "代码搜索",
    category: "search",
    desc: "按文本或正则在工作区代码中检索匹配行",
  },
  find_by_name: {
    label: "查找文件",
    category: "search",
    desc: "按文件名模式定位工作区文件路径",
  },
  search_web: {
    label: "网页搜索",
    category: "search",
    desc: "检索公开网页资料与官方文档",
  },
  read_url_content: {
    label: "抓取网页",
    category: "search",
    desc: "读取指定网页 URL 的文本内容",
  },
  update_steps: {
    label: "更新进度清单",
    category: "agent",
    desc: "向用户同步当前任务的执行步骤状态",
  },
  invoke_subagent: {
    label: "派发子任务",
    category: "agent",
    desc: "启动独立上下文子代理执行调研或专项任务",
  },
  manage_subagents: {
    label: "管理子代理",
    category: "agent",
    desc: "列出或终止运行中的子代理会话",
  },
  define_subagent: {
    label: "定义子代理",
    category: "agent",
    desc: "注册自定义子代理角色与工具权限",
  },
  send_message: {
    label: "代理间通信",
    category: "agent",
    desc: "向父级、子代理或同伴代理发送消息",
  },
  run_workflow: {
    label: "运行工作流",
    category: "agent",
    desc: "执行多代理并行或流水线编排脚本",
  },
  enter_plan_mode: {
    label: "进入规划模式",
    category: "agent",
    desc: "切换至只读分析与规划阶段",
  },
  exit_plan_mode: {
    label: "退出规划模式",
    category: "agent",
    desc: "提交规划方案等待确认后执行",
  },
  ask_question: {
    label: "发起提问",
    category: "agent",
    desc: "以选项形式向用户澄清需求",
  },
  finish: {
    label: "结束流程",
    category: "agent",
    desc: "标记当前子代理或任务阶段完成",
  },
  call_mcp_tool: {
    label: "调用 MCP 工具",
    category: "mcp",
    desc: "调用已配置的外部 MCP 服务工具",
  },
  list_resources: {
    label: "列出 MCP 资源",
    category: "mcp",
    desc: "获取外部 MCP 服务暴露的资源列表",
  },
  read_resource: {
    label: "读取 MCP 资源",
    category: "mcp",
    desc: "读取外部 MCP 服务的指定资源",
  },
  generate_image: {
    label: "生成图片",
    category: "mcp",
    desc: "调用图像模型生成或编辑图片资源",
  },
};

function resolveToolMeta(toolName: string): ToolMeta {
  const known = TOOL_CATALOG[toolName];
  if (known) return known;
  const lower = toolName.toLowerCase();
  if (lower.includes("mcp") || lower.startsWith("ctx_")) {
    return { label: "MCP 扩展工具", category: "mcp", desc: "外部 MCP 服务提供的工具" };
  }
  if (lower.includes("file") || lower.includes("dir") || lower.includes("patch")) {
    return { label: "文件工具", category: "files", desc: "文件与目录相关操作工具" };
  }
  return { label: "扩展工具", category: "other", desc: "未内置分类的扩展或自定义工具" };
}

function rateBadgeClass(pct: number, errors: number): string {
  if (errors === 0) return "text-zinc-400 dark:text-zinc-500";
  if (pct >= ERROR_RATE_DANGER_PCT) {
    return "rounded bg-rose-50 px-1.5 py-0.5 font-semibold text-rose-700 dark:bg-rose-500/15 dark:text-rose-300";
  }
  if (pct >= ERROR_RATE_WARN_PCT) {
    return "rounded bg-amber-50 px-1.5 py-0.5 font-semibold text-amber-700 dark:bg-amber-500/15 dark:text-amber-300";
  }
  return "text-zinc-600 dark:text-zinc-300";
}

function extractPreviewField(raw: string, key: string): string | null {
  const marker = `"${key}":"`;
  const idx = raw.indexOf(marker);
  if (idx === -1) return null;
  let i = idx + marker.length;
  let out = "";
  while (i < raw.length) {
    const ch = raw[i];
    if (ch === "\\" && i + 1 < raw.length) {
      const next = raw[i + 1];
      if (next === "n" || next === "r" || next === "t") {
        out += " ";
      } else {
        out += next;
      }
      i += 2;
      continue;
    }
    if (ch === '"') break;
    out += ch;
    i += 1;
  }
  const cleaned = out.trim().replace(/^"(.*)"$/, "$1").trim();
  return cleaned || null;
}

function summarizeArgsPreview(raw: string): { label: string; value: string } | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;

  const cmd = extractPreviewField(trimmed, "CommandLine");
  if (cmd) return { label: "命令", value: cmd };

  const path =
    extractPreviewField(trimmed, "Path") ??
    extractPreviewField(trimmed, "TargetFile") ??
    extractPreviewField(trimmed, "AbsolutePath") ??
    extractPreviewField(trimmed, "DirectoryPath");
  if (path) return { label: "路径", value: path };

  const server = extractPreviewField(trimmed, "ServerName");
  const mcpTool = extractPreviewField(trimmed, "ToolName");
  if (server || mcpTool) {
    return {
      label: "MCP",
      value: [server, mcpTool].filter(Boolean).join(" / "),
    };
  }

  const query =
    extractPreviewField(trimmed, "query") ??
    extractPreviewField(trimmed, "Query") ??
    extractPreviewField(trimmed, "Pattern");
  if (query) return { label: "查询", value: query };

  const prompt =
    extractPreviewField(trimmed, "Prompt") ?? extractPreviewField(trimmed, "prompt");
  if (prompt) return { label: "指令", value: prompt };

  const role =
    extractPreviewField(trimmed, "Role") ?? extractPreviewField(trimmed, "TypeName");
  if (role) return { label: "代理", value: role };

  const action = extractPreviewField(trimmed, "Action");
  if (action) return { label: "操作", value: action };

  return { label: "参数", value: trimmed };
}

export function ToolsView({ filter, refreshKey, onInspectSession }: ToolsViewProps) {
  const [tools, setTools] = useState<ToolRow[]>([]);
  const [loading, setLoading] = useState(false);
  const [loadError, setLoadError] = useState("");
  const [sortKey, setSortKey] = useState<SortKey>("calls");
  const [onlyFailed, setOnlyFailed] = useState(false);
  const [categoryFilter, setCategoryFilter] = useState<ToolCategory | "all">("all");
  const [search, setSearch] = useState("");

  const [selectedToolName, setSelectedToolName] = useState<string | null>(null);
  const [callsOnlyErrors, setCallsOnlyErrors] = useState(false);
  const [calls, setCalls] = useState<ToolCallItem[]>([]);
  const [loadingCalls, setLoadingCalls] = useState(false);
  const [callsError, setCallsError] = useState("");
  const [expandedCallKey, setExpandedCallKey] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    api
      .tools(filter, TOOL_FETCH_LIMIT)
      .then((list) => {
        if (cancelled) return;
        setTools(list);
        setLoadError("");
        setSelectedToolName((prev) => {
          if (prev && list.some((t) => t.tool_name === prev)) return prev;
          const first = list[0];
          if (!first) return null;
          setCallsOnlyErrors(first.errors > 0);
          return first.tool_name;
        });
      })
      .catch((e: unknown) => {
        if (!cancelled) setLoadError(e instanceof Error ? e.message : String(e));
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [filter, refreshKey]);

  const selectedTool = useMemo(
    () => tools.find((t) => t.tool_name === selectedToolName) ?? null,
    [tools, selectedToolName]
  );

  useEffect(() => {
    if (!selectedToolName) {
      setCalls([]);
      setCallsError("");
      return;
    }
    let cancelled = false;
    setLoadingCalls(true);
    setExpandedCallKey(null);
    api
      .toolCalls(filter, {
        tool: selectedToolName,
        onlyErrors: callsOnlyErrors,
        limit: CALLS_FETCH_LIMIT,
      })
      .then((items) => {
        if (cancelled) return;
        setCalls(items);
        setCallsError("");
      })
      .catch((e: unknown) => {
        if (!cancelled) setCallsError(e instanceof Error ? e.message : String(e));
      })
      .finally(() => {
        if (!cancelled) setLoadingCalls(false);
      });
    return () => {
      cancelled = true;
    };
  }, [filter, refreshKey, selectedToolName, callsOnlyErrors]);

  const selectTool = (tool: ToolRow, forceOnlyErrors?: boolean) => {
    setSelectedToolName(tool.tool_name);
    setCallsOnlyErrors(forceOnlyErrors !== undefined ? forceOnlyErrors : tool.errors > 0);
  };

  const totals = useMemo(() => {
    const callsTotal = tools.reduce((s, t) => s + t.calls, 0);
    const errorsTotal = tools.reduce((s, t) => s + t.errors, 0);
    const topTool = tools.length > 0 ? tools[0] : null;
    const riskCandidates = tools
      .filter((t) => t.calls >= MIN_CALLS_FOR_RATE_RANK && t.errors > 0)
      .sort((a, b) => b.error_rate_pct - a.error_rate_pct || b.errors - a.errors);
    const riskiestTool = riskCandidates[0] ?? null;

    return {
      calls: callsTotal,
      errors: errorsTotal,
      ratePct: callsTotal > 0 ? (errorsTotal / callsTotal) * 100 : 0,
      failedTools: tools.filter((t) => t.errors > 0).length,
      topTool,
      riskiestTool,
    };
  }, [tools]);

  const categoryBreakdown = useMemo(() => {
    const buckets: Record<ToolCategory, { calls: number; errors: number; count: number }> = {
      files: { calls: 0, errors: 0, count: 0 },
      shell: { calls: 0, errors: 0, count: 0 },
      search: { calls: 0, errors: 0, count: 0 },
      agent: { calls: 0, errors: 0, count: 0 },
      mcp: { calls: 0, errors: 0, count: 0 },
      other: { calls: 0, errors: 0, count: 0 },
    };
    for (const t of tools) {
      const meta = resolveToolMeta(t.tool_name);
      buckets[meta.category].calls += t.calls;
      buckets[meta.category].errors += t.errors;
      buckets[meta.category].count += 1;
    }
    return CATEGORY_ORDER.map((cat) => ({
      category: cat,
      ...CATEGORY_META[cat],
      ...buckets[cat],
      sharePct: totals.calls > 0 ? (buckets[cat].calls / totals.calls) * 100 : 0,
    })).filter((c) => c.count > 0);
  }, [tools, totals.calls]);

  const rows = useMemo(() => {
    const q = search.trim().toLowerCase();
    const rate = (t: ToolRow) => (t.calls > 0 ? t.errors / t.calls : 0);
    return tools
      .filter((t) => {
        if (onlyFailed && t.errors === 0) return false;
        const meta = resolveToolMeta(t.tool_name);
        if (categoryFilter !== "all" && meta.category !== categoryFilter) return false;
        if (sortKey === "error_rate" && t.calls < MIN_CALLS_FOR_RATE_RANK) return false;
        if (!q) return true;
        return (
          t.tool_name.toLowerCase().includes(q) ||
          meta.label.toLowerCase().includes(q) ||
          meta.desc.toLowerCase().includes(q) ||
          CATEGORY_META[meta.category].label.toLowerCase().includes(q)
        );
      })
      .sort((a, b) => {
        if (sortKey === "errors") return b.errors - a.errors || b.calls - a.calls;
        if (sortKey === "error_rate") return rate(b) - rate(a) || b.calls - a.calls;
        return b.calls - a.calls;
      });
  }, [tools, onlyFailed, categoryFilter, sortKey, search]);

  const maxCalls = Math.max(1, ...rows.map((t) => t.calls));
  const selectedMeta = selectedTool ? resolveToolMeta(selectedTool.tool_name) : null;
  const selectedSharePct =
    selectedTool && totals.calls > 0 ? (selectedTool.calls / totals.calls) * 100 : 0;
  const selectedSuccessPct =
    selectedTool && selectedTool.calls > 0
      ? ((selectedTool.calls - selectedTool.errors) / selectedTool.calls) * 100
      : 100;

  return (
    <div className="space-y-4">
      {loadError && (
        <div
          role="alert"
          className="rounded-xl border border-rose-200 bg-rose-50 px-4 py-3 text-sm text-rose-700 dark:border-rose-400/30 dark:bg-rose-500/10 dark:text-rose-300"
        >
          工具数据加载失败：{loadError}
        </div>
      )}

      <div className="grid grid-cols-2 gap-3.5 lg:grid-cols-4">
        <div className="card px-4 py-3.5">
          <div className="text-xs text-zinc-500 dark:text-zinc-400">总调用次数</div>
          <div className="mt-1 font-mono text-2xl font-bold tabular-nums text-zinc-900 dark:text-zinc-100">
            {totals.calls.toLocaleString()}
          </div>
          <div className="mt-1 text-[11px] text-zinc-500 dark:text-zinc-400">
            覆盖 {tools.length} 种工具
          </div>
        </div>

        <div className="card px-4 py-3.5">
          <div className="text-xs text-zinc-500 dark:text-zinc-400">整体失败率</div>
          <div
            className={`mt-1 font-mono text-2xl font-bold tabular-nums ${
              totals.ratePct >= ERROR_RATE_DANGER_PCT
                ? "text-rose-600 dark:text-rose-400"
                : totals.ratePct >= ERROR_RATE_WARN_PCT
                ? "text-amber-600 dark:text-amber-400"
                : "text-zinc-900 dark:text-zinc-100"
            }`}
          >
            {totals.ratePct.toFixed(2)}%
          </div>
          <div className="mt-1 font-mono text-[11px] tabular-nums text-zinc-500 dark:text-zinc-400">
            失败 {totals.errors.toLocaleString()} 次 · {totals.failedTools} 种工具异常
          </div>
        </div>

        <button
          type="button"
          disabled={!totals.topTool}
          onClick={() => {
            if (!totals.topTool) return;
            setCategoryFilter("all");
            setSearch("");
            selectTool(totals.topTool, false);
          }}
          className="card px-4 py-3.5 text-left transition hover:border-zinc-300 disabled:cursor-default dark:hover:border-white/20"
        >
          <div className="text-xs text-zinc-500 dark:text-zinc-400">最高频工具</div>
          {totals.topTool ? (
            <>
              <div className="mt-1 flex items-baseline gap-1.5 truncate">
                <span className="truncate text-base font-bold text-zinc-900 dark:text-zinc-100">
                  {resolveToolMeta(totals.topTool.tool_name).label}
                </span>
                <span className="truncate font-mono text-[11px] text-zinc-400">
                  {totals.topTool.tool_name}
                </span>
              </div>
              <div className="mt-1 font-mono text-[11px] tabular-nums text-zinc-500 dark:text-zinc-400">
                {totals.topTool.calls.toLocaleString()} 次 · 占{" "}
                {totals.calls > 0
                  ? ((totals.topTool.calls / totals.calls) * 100).toFixed(1)
                  : "0.0"}
                %
              </div>
            </>
          ) : (
            <div className="mt-1 text-sm text-zinc-400">—</div>
          )}
        </button>

        <button
          type="button"
          disabled={!totals.riskiestTool}
          onClick={() => {
            if (!totals.riskiestTool) return;
            setCategoryFilter("all");
            setSearch("");
            selectTool(totals.riskiestTool, true);
          }}
          className="card px-4 py-3.5 text-left transition hover:border-zinc-300 disabled:cursor-default dark:hover:border-white/20"
        >
          <div className="flex items-center justify-between gap-2 text-xs text-zinc-500 dark:text-zinc-400">
            <span>最不稳定工具</span>
            {totals.riskiestTool && (
              <span className="text-[10px] text-rose-500">点击排查</span>
            )}
          </div>
          {totals.riskiestTool ? (
            <>
              <div className="mt-1 flex items-baseline gap-1.5 truncate">
                <span className="truncate text-base font-bold text-rose-600 dark:text-rose-400">
                  {resolveToolMeta(totals.riskiestTool.tool_name).label}
                </span>
                <span className="truncate font-mono text-[11px] text-zinc-400">
                  {totals.riskiestTool.tool_name}
                </span>
              </div>
              <div className="mt-1 font-mono text-[11px] tabular-nums text-zinc-500 dark:text-zinc-400">
                失败率 {totals.riskiestTool.error_rate_pct.toFixed(1)}%（
                {totals.riskiestTool.errors}/{totals.riskiestTool.calls}）
              </div>
            </>
          ) : (
            <>
              <div className="mt-1 flex items-center gap-1.5 text-base font-semibold text-emerald-600 dark:text-emerald-400">
                <CheckCircle2 className="h-4 w-4" />
                运行稳定
              </div>
              <div className="mt-1 text-[11px] text-zinc-400">无调用 ≥ 5 次的失败工具</div>
            </>
          )}
        </button>
      </div>

      {categoryBreakdown.length > 0 && (
        <div className="card space-y-2.5 px-4 py-3">
          <div className="flex h-2 w-full overflow-hidden rounded-full bg-zinc-100 dark:bg-white/[0.06]">
            {categoryBreakdown.map((c) => (
              <button
                key={c.category}
                type="button"
                onClick={() =>
                  setCategoryFilter((prev) => (prev === c.category ? "all" : c.category))
                }
                title={`${c.label}：${c.calls.toLocaleString()} 次（${c.sharePct.toFixed(1)}%），失败 ${c.errors} 次`}
                style={{ width: `${Math.max(c.sharePct, 0.8)}%` }}
                className={`h-full transition-opacity ${c.bar} ${
                  categoryFilter !== "all" && categoryFilter !== c.category
                    ? "opacity-25"
                    : "hover:opacity-85"
                }`}
              />
            ))}
          </div>

          <div className="flex flex-wrap items-center gap-1.5 text-xs">
            <button
              type="button"
              onClick={() => setCategoryFilter("all")}
              className={`rounded-md px-2 py-1 text-xs font-medium transition ${
                categoryFilter === "all"
                  ? "bg-zinc-900 text-white dark:bg-white dark:text-zinc-900"
                  : "bg-zinc-100 text-zinc-600 hover:text-zinc-900 dark:bg-white/[0.06] dark:text-zinc-300"
              }`}
            >
              全部 ({tools.length})
            </button>
            {categoryBreakdown.map((c) => {
              const active = categoryFilter === c.category;
              return (
                <button
                  key={c.category}
                  type="button"
                  onClick={() =>
                    setCategoryFilter((prev) => (prev === c.category ? "all" : c.category))
                  }
                  className={`inline-flex items-center gap-1.5 rounded-md px-2 py-1 text-xs font-medium transition ${
                    active
                      ? "bg-zinc-900 text-white dark:bg-white dark:text-zinc-900"
                      : "bg-zinc-100/80 text-zinc-600 hover:bg-zinc-200/70 dark:bg-white/[0.05] dark:text-zinc-300 dark:hover:bg-white/10"
                  }`}
                >
                  <span className={`h-2 w-2 rounded-full ${c.dot}`} />
                  <span>{c.label}</span>
                  <span className="font-mono text-[11px] opacity-75 tabular-nums">
                    {c.sharePct.toFixed(1)}%
                  </span>
                </button>
              );
            })}
          </div>
        </div>
      )}

      <div className="grid grid-cols-1 gap-5 lg:grid-cols-12">
        <div className="card flex flex-col overflow-hidden lg:col-span-7">
          <div className="flex flex-wrap items-center justify-between gap-2 border-b border-zinc-200 px-3.5 py-2.5 dark:border-white/[0.08]">
            <div className="relative min-w-[170px] flex-1">
              <Search className="pointer-events-none absolute left-2.5 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-zinc-400" />
              <input
                type="text"
                value={search}
                onChange={(e) => setSearch(e.target.value)}
                placeholder="搜索工具名或用途…"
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

            <div className="flex flex-wrap items-center gap-1.5">
              <button
                type="button"
                onClick={() => setOnlyFailed((v) => !v)}
                className={`h-8 rounded-md border px-2.5 text-xs font-medium transition ${
                  onlyFailed
                    ? "border-rose-300 bg-rose-50 text-rose-700 dark:border-rose-400/40 dark:bg-rose-500/15 dark:text-rose-300"
                    : "border-zinc-200 bg-white text-zinc-600 hover:text-zinc-900 dark:border-white/10 dark:bg-transparent dark:text-zinc-300"
                }`}
              >
                仅看有失败
              </button>

              <div className="inline-flex rounded-md border border-zinc-200 bg-zinc-50 p-0.5 dark:border-white/10 dark:bg-white/[0.03]">
                {SORT_OPTIONS.map(([k, label]) => (
                  <button
                    key={k}
                    type="button"
                    onClick={() => setSortKey(k)}
                    className={`h-7 rounded px-2 text-xs font-medium transition ${
                      sortKey === k
                        ? "bg-white text-zinc-900 shadow-2xs dark:bg-white/12 dark:text-white"
                        : "text-zinc-500 hover:text-zinc-900 dark:text-zinc-400"
                    }`}
                  >
                    {label}
                  </button>
                ))}
              </div>
            </div>
          </div>

          {sortKey === "error_rate" && (
            <div className="border-b border-zinc-100 bg-zinc-50/70 px-3.5 py-1.5 text-[11px] text-zinc-500 dark:border-white/[0.06] dark:bg-white/[0.02] dark:text-zinc-400">
              按失败率排序时自动过滤调用次数 &lt; {MIN_CALLS_FOR_RATE_RANK} 的小样本工具
            </div>
          )}

          {rows.length === 0 ? (
            <div className="p-12 text-center text-xs text-zinc-400">
              {loading ? "正在加载工具统计..." : "当前筛选条件下没有匹配的工具记录"}
            </div>
          ) : (
            <div className="max-h-[580px] overflow-y-auto">
              <table className="w-full table-fixed text-left text-xs">
                <thead className="sticky top-0 z-10 bg-zinc-50 text-zinc-500 dark:bg-[#1e222b] dark:text-zinc-400">
                  <tr className="border-b border-zinc-200 dark:border-white/[0.08]">
                    <th className="w-[40%] py-2 pl-3.5 pr-2">工具</th>
                    <th className="w-[34%] px-2 py-2">调用量 / 占比</th>
                    <th className="w-[12%] px-2 py-2 text-right">失败</th>
                    <th className="w-[14%] py-2 pl-2 pr-3.5 text-right">失败率</th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-zinc-100 dark:divide-white/[0.06]">
                  {rows.map((t) => {
                    const meta = resolveToolMeta(t.tool_name);
                    const cat = CATEGORY_META[meta.category];
                    const active = t.tool_name === selectedToolName;
                    const ratePct = t.calls > 0 ? (t.errors / t.calls) * 100 : 0;
                    const sharePct = totals.calls > 0 ? (t.calls / totals.calls) * 100 : 0;
                    const barPct = (t.calls / maxCalls) * 100;

                    return (
                      <tr
                        key={t.tool_name}
                        onClick={() => selectTool(t)}
                        className={`cursor-pointer transition-colors ${
                          active
                            ? "bg-blue-50/80 dark:bg-blue-500/15"
                            : "hover:bg-zinc-50/80 dark:hover:bg-white/[0.025]"
                        }`}
                      >
                        <td className="py-2.5 pl-3.5 pr-2">
                          <div className="flex items-center gap-1.5">
                            <span className={`h-2 w-2 shrink-0 rounded-full ${cat.dot}`} />
                            <span className="truncate text-[13px] font-medium text-zinc-900 dark:text-zinc-100">
                              {meta.label}
                            </span>
                          </div>
                          <div
                            className="mt-0.5 truncate pl-3.5 font-mono text-[11px] text-zinc-500 dark:text-zinc-400"
                            title={t.tool_name}
                          >
                            {t.tool_name}
                          </div>
                        </td>

                        <td className="px-2 py-2.5">
                          <div className="flex items-baseline justify-between gap-2 font-mono tabular-nums">
                            <span className="font-semibold text-zinc-800 dark:text-zinc-200">
                              {t.calls.toLocaleString()}
                            </span>
                            <span className="text-[11px] text-zinc-400">
                              {sharePct >= 0.1 ? `${sharePct.toFixed(1)}%` : "<0.1%"}
                            </span>
                          </div>
                          <div className="mt-1 h-1.5 w-full overflow-hidden rounded-full bg-zinc-100 dark:bg-white/[0.06]">
                            <div
                              style={{ width: `${Math.max(barPct, 1.5)}%` }}
                              className={`h-full rounded-full ${cat.bar}`}
                            />
                          </div>
                        </td>

                        <td
                          className={`px-2 py-2.5 text-right font-mono tabular-nums ${
                            t.errors > 0
                              ? "font-semibold text-rose-600 dark:text-rose-400"
                              : "text-zinc-400"
                          }`}
                        >
                          {t.errors.toLocaleString()}
                        </td>

                        <td className="py-2.5 pl-2 pr-3.5 text-right font-mono tabular-nums">
                          <span className={rateBadgeClass(ratePct, t.errors)}>
                            {ratePct.toFixed(1)}%
                          </span>
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
          )}
        </div>

        <div className="card flex flex-col overflow-hidden lg:col-span-5">
          {!selectedTool || !selectedMeta ? (
            <div className="flex h-72 flex-col items-center justify-center gap-2 p-6 text-center text-xs text-zinc-400">
              <Wrench className="h-5 w-5 opacity-50" />
              <span>点击左侧任意工具查看最近调用记录与失败现场</span>
            </div>
          ) : (
            <>
              <div className="space-y-3 border-b border-zinc-200 p-4 dark:border-white/[0.08]">
                <div className="flex items-start justify-between gap-2">
                  <div className="min-w-0">
                    <div className="flex flex-wrap items-center gap-1.5">
                      <h3 className="text-sm font-bold text-zinc-900 dark:text-zinc-100">
                        {selectedMeta.label}
                      </h3>
                      <span
                        className={`rounded px-1.5 py-0.5 text-[10px] font-medium ${
                          CATEGORY_META[selectedMeta.category].badge
                        }`}
                      >
                        {CATEGORY_META[selectedMeta.category].label}
                      </span>
                    </div>
                    <div className="mt-0.5 font-mono text-xs text-zinc-500 dark:text-zinc-400">
                      {selectedTool.tool_name}
                    </div>
                    <p className="mt-1 text-xs text-zinc-500 dark:text-zinc-400">
                      {selectedMeta.desc}
                    </p>
                  </div>
                </div>

                <div className="grid grid-cols-3 gap-2">
                  <div className="card-muted px-2.5 py-1.5">
                    <div className="text-[10px] text-zinc-500">总调用</div>
                    <div className="font-mono text-xs font-bold tabular-nums text-zinc-900 dark:text-zinc-100">
                      {selectedTool.calls.toLocaleString()}
                      <span className="ml-1 font-normal text-zinc-400">
                        ({selectedSharePct.toFixed(1)}%)
                      </span>
                    </div>
                  </div>
                  <div className="card-muted px-2.5 py-1.5">
                    <div className="text-[10px] text-zinc-500">失败次数</div>
                    <div
                      className={`font-mono text-xs font-bold tabular-nums ${
                        selectedTool.errors > 0
                          ? "text-rose-600 dark:text-rose-400"
                          : "text-zinc-900 dark:text-zinc-100"
                      }`}
                    >
                      {selectedTool.errors.toLocaleString()}
                    </div>
                  </div>
                  <div className="card-muted px-2.5 py-1.5">
                    <div className="text-[10px] text-zinc-500">成功率</div>
                    <div className="font-mono text-xs font-bold tabular-nums text-emerald-600 dark:text-emerald-400">
                      {selectedSuccessPct.toFixed(1)}%
                    </div>
                  </div>
                </div>

                <div className="flex h-1.5 w-full overflow-hidden rounded-full bg-zinc-100 dark:bg-white/[0.06]">
                  <div
                    style={{ width: `${selectedSuccessPct}%` }}
                    className="h-full bg-emerald-500"
                  />
                  <div
                    style={{ width: `${Math.max(100 - selectedSuccessPct, 0)}%` }}
                    className="h-full bg-rose-500"
                  />
                </div>
              </div>

              <div className="flex items-center justify-between gap-2 border-b border-zinc-200 px-4 py-2 dark:border-white/[0.08]">
                <div className="inline-flex rounded-md border border-zinc-200 bg-zinc-50 p-0.5 dark:border-white/10 dark:bg-white/[0.03]">
                  <button
                    type="button"
                    onClick={() => setCallsOnlyErrors(true)}
                    className={`h-6 rounded px-2 text-[11px] font-medium transition ${
                      callsOnlyErrors
                        ? "bg-white text-rose-600 shadow-2xs dark:bg-white/12 dark:text-rose-300"
                        : "text-zinc-500 hover:text-zinc-900 dark:text-zinc-400"
                    }`}
                  >
                    仅看失败 ({selectedTool.errors})
                  </button>
                  <button
                    type="button"
                    onClick={() => setCallsOnlyErrors(false)}
                    className={`h-6 rounded px-2 text-[11px] font-medium transition ${
                      !callsOnlyErrors
                        ? "bg-white text-zinc-900 shadow-2xs dark:bg-white/12 dark:text-white"
                        : "text-zinc-500 hover:text-zinc-900 dark:text-zinc-400"
                    }`}
                  >
                    全部最近调用
                  </button>
                </div>
                <span className="font-mono text-[11px] text-zinc-400 tabular-nums">
                  {loadingCalls ? "加载中…" : `展示 ${calls.length} 条`}
                </span>
              </div>

              {callsError && (
                <div className="m-3 rounded-lg border border-rose-200 bg-rose-50 px-3 py-2 text-xs text-rose-700 dark:border-rose-400/30 dark:bg-rose-500/10 dark:text-rose-300">
                  调用明细加载失败：{callsError}
                </div>
              )}

              <div className="max-h-[445px] divide-y divide-zinc-100 overflow-y-auto dark:divide-white/[0.06]">
                {loadingCalls && calls.length === 0 ? (
                  <div className="py-14 text-center text-xs text-zinc-400">
                    正在加载调用记录...
                  </div>
                ) : calls.length === 0 ? (
                  <div className="px-4 py-14 text-center text-xs text-zinc-400">
                    {callsOnlyErrors
                      ? "该工具在当前筛选范围内没有失败记录"
                      : "当前筛选范围内暂无调用记录"}
                  </div>
                ) : (
                  calls.map((c) => {
                    const rowKey = `${c.conversation_id}-${c.step_index}-${c.tool_idx}`;
                    const summary = summarizeArgsPreview(c.args_preview);
                    const isExpanded = expandedCallKey === rowKey;
                    const canExpandArgs =
                      c.args_preview.trim().length > 0 &&
                      (!summary || c.args_preview.trim() !== summary.value);

                    return (
                      <div key={rowKey} className="space-y-1.5 px-4 py-3 text-xs">
                        <div className="flex items-center justify-between gap-2">
                          <div className="flex min-w-0 items-center gap-1.5 font-mono text-[11px] text-zinc-500 tabular-nums">
                            <span
                              className={`h-2 w-2 shrink-0 rounded-full ${
                                c.is_error ? "bg-rose-500" : "bg-emerald-500"
                              }`}
                            />
                            <span>#{c.step_index}</span>
                            <span>·</span>
                            <span className="truncate">{fmtTime(c.created_ts)}</span>
                          </div>
                          <button
                            type="button"
                            onClick={() => onInspectSession(c.conversation_id)}
                            title="前往历史会话复盘完整上下文"
                            className="inline-flex shrink-0 items-center gap-1 rounded px-1.5 py-0.5 text-[11px] font-medium text-blue-600 transition hover:bg-blue-50 dark:text-blue-400 dark:hover:bg-blue-500/15"
                          >
                            查看会话
                            <ExternalLink className="h-3 w-3" />
                          </button>
                        </div>

                        <div className="flex items-center justify-between gap-2">
                          <div className="min-w-0 truncate font-medium text-zinc-800 dark:text-zinc-200">
                            <span className="text-zinc-500 dark:text-zinc-400">
                              {c.project_name}
                            </span>
                            <span className="mx-1 text-zinc-300 dark:text-zinc-600">/</span>
                            <span title={c.session_title}>{c.session_title}</span>
                          </div>
                          {c.model && (
                            <span className="shrink-0 rounded bg-zinc-100 px-1.5 py-0.5 font-mono text-[10px] text-zinc-500 dark:bg-white/[0.07] dark:text-zinc-400">
                              {c.model}
                            </span>
                          )}
                        </div>

                        {summary && (
                          <button
                            type="button"
                            disabled={!canExpandArgs}
                            onClick={() =>
                              setExpandedCallKey((prev) => (prev === rowKey ? null : rowKey))
                            }
                            title={canExpandArgs ? "点击切换原始参数预览" : undefined}
                            className={`block w-full rounded-md border border-zinc-200/80 bg-zinc-50/80 px-2.5 py-1.5 text-left font-mono text-[11px] text-zinc-700 dark:border-white/[0.07] dark:bg-white/[0.03] dark:text-zinc-300 ${
                              canExpandArgs
                                ? "cursor-pointer hover:border-zinc-300 dark:hover:border-white/15"
                                : "cursor-default"
                            }`}
                          >
                            {isExpanded ? (
                              <span className="break-all whitespace-pre-wrap">
                                {c.args_preview}
                              </span>
                            ) : (
                              <span className="flex items-baseline gap-1.5">
                                <span className="shrink-0 font-sans text-[10px] text-zinc-400">
                                  {summary.label}
                                </span>
                                <span className="truncate">{summary.value}</span>
                              </span>
                            )}
                          </button>
                        )}

                        {c.error_text ? (
                          <div className="flex items-start gap-1.5 rounded-md border border-rose-200/80 bg-rose-50 px-2.5 py-1.5 font-mono text-[11px] break-all text-rose-700 dark:border-rose-400/30 dark:bg-rose-500/10 dark:text-rose-300">
                            <AlertTriangle className="mt-0.5 h-3 w-3 shrink-0" />
                            <span>{c.error_text}</span>
                          </div>
                        ) : c.is_error ? (
                          <div className="text-[11px] text-zinc-400">
                            工具返回错误（或被前置 Hook 拦截），点击「查看会话」核对上下文
                          </div>
                        ) : null}
                      </div>
                    );
                  })
                )}
              </div>
            </>
          )}
        </div>
      </div>
    </div>
  );
}
