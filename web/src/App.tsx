import { useCallback, useEffect, useState } from "react";
import {
  Activity,
  AlertTriangle,
  CalendarRange,
  Coins,
  Download,
  Home,
  ListTree,
  Menu,
  Moon,
  RefreshCw,
  SlidersHorizontal,
  Settings2,
  Sparkles,
  Sun,
  Terminal,
  Users,
  WifiOff,
  Wrench,
  X,
} from "lucide-react";
import {
  AccountRow,
  FilterOptions,
  FilterState,
  ModelRow,
  ProjectRow,
  SummaryStats,
  TimeSeriesPoint,
  UpdateInfo,
  VaultOverviewResponse,
  api,
} from "./api";
import { OverviewView } from "./views/OverviewView";
import { AccountsQuotaView } from "./views/AccountsQuotaView";
import { RequestsView } from "./views/RequestsView";
import { SessionsView } from "./views/SessionsView";
import { ToolsView } from "./views/ToolsView";
import { PricingView } from "./views/PricingView";
import { StatuslineView } from "./views/StatuslineView";
import { AgyConfigFocus, AgyConfigView } from "./views/AgyConfigView";
import { TokenAdvisorPanel } from "./components/TokenAdvisorPanel";
import { ToastHost } from "./components/ToastHost";
import { previousRange } from "./lib/period";
import {
  DEFAULT_RANGE,
  TabId,
  readFilterFromQuery,
  readStoredTheme,
  readTabFromHash,
  storeTheme,
  writeUrlState,
} from "./lib/urlState";

const RANGES: Array<[string, string]> = [
  ["today", "今天"],
  ["yesterday", "昨天"],
  ["7d", "7 天"],
  ["30d", "30 天"],
  ["month", "本月"],
  ["all", "全部"],
];

const TAB_META: Record<TabId, { title: string; subtitle: string }> = {
  overview: {
    title: "主页概览",
    subtitle: "用量趋势、当前账号实时配额与核心统计",
  },
  accounts: {
    title: "账号与配额",
    subtitle: "多账号手动切换、5h / 7d 双窗口与图片生成剩余额度",
  },
  advisor: {
    title: "消耗诊断",
    subtitle: "0-Token 本地规则预处理，按需授权 agy 只读审查并生成可执行优化建议",
  },
  requests: {
    title: "请求明细",
    subtitle: "按时间或 Token 检索每次 LLM 调用与工具触发记录",
  },
  sessions: {
    title: "历史会话",
    subtitle: "复盘每次 agy 对话的上下文变化、自动压缩节点、后台子任务与续聊命令",
  },
  tools: {
    title: "工具统计",
    subtitle: "按调用量、失败数与失败率排查高频及不稳定的工具",
  },
  pricing: {
    title: "模型定价",
    subtitle: "在线同步公开价格或按模型配置自定义单价",
  },
  statusline: {
    title: "状态栏配置",
    subtitle: "可视化调整 agy-statusline 主题、进度条、显示模块与告警阈值，实时终端预览",
  },
  agyconfig: {
    title: "agy 配置",
    subtitle: "管理 agy 参数、自动压缩、全局提示词 GEMINI.md、MCP 服务与 Skills（修改仅对新会话生效）",
  },
};

const UPDATE_RESTART_POLL_ATTEMPTS = 30;
const UPDATE_RESTART_POLL_INTERVAL_MS = 1000;

function todayIso(): string {
  const d = new Date();
  const y = d.getFullYear();
  const m = String(d.getMonth() + 1).padStart(2, "0");
  const day = String(d.getDate()).padStart(2, "0");
  return `${y}-${m}-${day}`;
}

export function App() {
  const [tab, setTab] = useState<TabId>(readTabFromHash);
  const [mobileNavOpen, setMobileNavOpen] = useState(false);
  const [dark, setDark] = useState(readStoredTheme);
  const [filter, setFilter] = useState<FilterState>(readFilterFromQuery);
  const [customStart, setCustomStart] = useState(() => {
    const range = readFilterFromQuery().range;
    return range.includes("..") ? range.split("..")[0] : "";
  });
  const [customEnd, setCustomEnd] = useState(() => {
    const range = readFilterFromQuery().range;
    return range.includes("..") ? range.split("..")[1] : "";
  });
  const isCustomRange = filter.range.includes("..");

  const applyCustomRange = (start: string, end: string) => {
    setCustomStart(start);
    setCustomEnd(end);
    if (start || end) {
      const normalizedStart = start && end && start > end ? end : start;
      const normalizedEnd = start && end && start > end ? start : end;
      setFilter((f) => ({ ...f, range: `${normalizedStart}..${normalizedEnd}` }));
    } else {
      setFilter((f) => ({ ...f, range: DEFAULT_RANGE }));
    }
  };

  const [granularity, setGranularity] = useState<"day" | "hour">("day");
  const [options, setOptions] = useState<FilterOptions>({
    projects: [],
    models: [],
    accounts: [],
  });
  const [summary, setSummary] = useState<SummaryStats | null>(null);
  const [prevSummary, setPrevSummary] = useState<SummaryStats | null>(null);
  const [timeseries, setTimeseries] = useState<TimeSeriesPoint[]>([]);
  const [models, setModels] = useState<ModelRow[]>([]);
  const [projects, setProjects] = useState<ProjectRow[]>([]);
  const [accounts, setAccounts] = useState<AccountRow[]>([]);
  const [vault, setVault] = useState<VaultOverviewResponse | null>(null);
  const [loading, setLoading] = useState(false);
  const [syncing, setSyncing] = useState(false);
  const [updateInfo, setUpdateInfo] = useState<UpdateInfo | null>(null);
  const [updating, setUpdating] = useState(false);
  const [updateError, setUpdateError] = useState("");
  const [sseConnected, setSseConnected] = useState(false);
  const [sseFailed, setSseFailed] = useState(false);
  const [loadError, setLoadError] = useState("");
  const [lastUpdated, setLastUpdated] = useState<number | null>(null);
  const [syncError, setSyncError] = useState("");
  const [refreshKey, setRefreshKey] = useState(0);
  const [vaultKey, setVaultKey] = useState(0);
  const [jumpSessionId, setJumpSessionId] = useState<string | null>(null);
  const [agyConfigFocus, setAgyConfigFocus] = useState<AgyConfigFocus | null>(null);

  const loadVault = useCallback(async () => {
    try {
      const res = await api.vaultAccounts();
      setVault(res);
    } catch {
      // Ignore transient load error
    }
  }, []);

  useEffect(() => {
    document.documentElement.classList.toggle("dark", dark);
    storeTheme(dark);
  }, [dark]);

  useEffect(() => {
    writeUrlState(tab, filter);
    document.title = `${TAB_META[tab].title} · AGY Tools`;
  }, [tab, filter]);

  useEffect(() => {
    const onHashChange = () => setTab(readTabFromHash());
    window.addEventListener("hashchange", onHashChange);
    return () => window.removeEventListener("hashchange", onHashChange);
  }, []);

  useEffect(() => {
    api.filters().then(setOptions).catch(() => {});
  }, [refreshKey]);

  useEffect(() => {
    loadVault();
  }, [loadVault, vaultKey]);

  useEffect(() => {
    const es = new EventSource("/api/events");
    let syncTimer: number | null = null;
    let vaultTimer: number | null = null;
    const scheduleRefresh = () => {
      if (syncTimer !== null) window.clearTimeout(syncTimer);
      syncTimer = window.setTimeout(() => {
        syncTimer = null;
        setRefreshKey((k) => k + 1);
      }, 350);
    };
    const scheduleVault = () => {
      if (vaultTimer !== null) window.clearTimeout(vaultTimer);
      vaultTimer = window.setTimeout(() => {
        vaultTimer = null;
        setVaultKey((k) => k + 1);
      }, 350);
    };
    es.onopen = () => {
      setSseConnected(true);
      setSseFailed(false);
    };
    es.onerror = () => {
      setSseConnected(false);
      setSseFailed(true);
    };
    es.addEventListener("sync", () => {
      scheduleRefresh();
    });
    es.addEventListener("accounts", () => {
      scheduleVault();
      scheduleRefresh();
    });
    return () => {
      if (syncTimer !== null) window.clearTimeout(syncTimer);
      if (vaultTimer !== null) window.clearTimeout(vaultTimer);
      es.close();
    };
  }, []);

  useEffect(() => {
    if (tab !== "overview") return;
    let cancelled = false;
    setLoading(true);
    const prevRange = previousRange(filter.range);
    Promise.all([
      api.summary(filter),
      api.timeseries(filter, granularity),
      api.models(filter),
      api.projects(filter),
      api.accounts(filter),
      prevRange
        ? api.summary({ ...filter, range: prevRange }).catch(() => null)
        : Promise.resolve(null),
    ])
      .then(([s, ts, m, p, a, prev]) => {
        if (cancelled) return;
        setSummary(s);
        setPrevSummary(prev);
        setTimeseries(ts);
        setModels(m);
        setProjects(p);
        setAccounts(a);
        setLoadError("");
        setLastUpdated(Date.now());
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
  }, [tab, filter, granularity, refreshKey]);

  useEffect(() => {
    api.updateCheck().then(setUpdateInfo).catch(() => {});
  }, []);

  const handleApplyUpdate = async () => {
    if (!updateInfo || updating) return;
    if (!window.confirm(`更新到 ${updateInfo.tag}？服务将自动重启。`)) return;
    setUpdating(true);
    setUpdateError("");
    try {
      const result = await api.updateApply();
      if (!result.restarting) {
        setUpdateInfo(null);
        setUpdateError("已更新，请手动重启 agy-tools 服务");
        return;
      }
      const targetVersion = updateInfo.latest_version;
      let sawDown = false;
      for (let i = 0; i < UPDATE_RESTART_POLL_ATTEMPTS; i++) {
        await new Promise((r) => setTimeout(r, UPDATE_RESTART_POLL_INTERVAL_MS));
        try {
          const res = await fetch("/api/health", {
            signal: AbortSignal.timeout(2000),
            cache: "no-store",
          });
          if (res.ok) {
            const body = (await res.json()) as { version?: string };
            if (sawDown || (body.version && body.version === targetVersion)) {
              window.location.reload();
              return;
            }
          }
        } catch {
          sawDown = true;
        }
      }
      setUpdateError("更新完成，但服务未在预期时间内恢复");
    } catch (e) {
      setUpdateError(e instanceof Error ? e.message : String(e));
    } finally {
      setUpdating(false);
    }
  };

  const handleManualSync = async () => {
    setSyncing(true);
    setSyncError("");
    try {
      await api.sync();
      if (!sseConnected) {
        setRefreshKey((k) => k + 1);
      }
    } catch (e) {
      setSyncError(e instanceof Error ? e.message : String(e));
    } finally {
      setSyncing(false);
    }
  };

  const handleInspectSession = useCallback((cid: string) => {
    setJumpSessionId(cid);
    setTab("sessions");
  }, []);

  const clearJumpSession = useCallback(() => {
    setJumpSessionId(null);
  }, []);

  const handleOpenCompactConfig = useCallback(() => {
    setAgyConfigFocus("compact");
    setTab("agyconfig");
  }, []);

  const clearAgyConfigFocus = useCallback(() => {
    setAgyConfigFocus(null);
  }, []);

  const handleJumpToAccountStats = useCallback((email: string) => {
    setFilter((f) => ({ ...f, account: email }));
    setTab("overview");
  }, []);

  const navGroups: Array<{
    label: string;
    items: Array<{ id: TabId; label: string; icon: typeof Home; badge?: number }>;
  }> = [
    {
      label: "监控",
      items: [
        { id: "overview", label: "主页概览", icon: Home },
        {
          id: "accounts",
          label: "账号与配额",
          icon: Users,
          badge: vault?.summary.total_accounts || undefined,
        },
      ],
    },
    {
      label: "复盘",
      items: [
        { id: "advisor", label: "消耗诊断", icon: Sparkles },
        { id: "sessions", label: "历史会话", icon: ListTree },
        { id: "requests", label: "请求明细", icon: Activity },
        { id: "tools", label: "工具统计", icon: Wrench },
      ],
    },
    {
      label: "配置",
      items: [
        { id: "pricing", label: "模型定价", icon: Coins },
        { id: "statusline", label: "状态栏配置", icon: SlidersHorizontal },
        { id: "agyconfig", label: "agy 配置", icon: Settings2 },
      ],
    },
  ];

  const activeEmail = vault?.summary.active_email || "";
  const activeEmailPrefix = activeEmail ? activeEmail.split("@")[0] : "";

  const showFilterBar =
    tab !== "pricing" &&
    tab !== "accounts" &&
    tab !== "advisor" &&
    tab !== "statusline" &&
    tab !== "agyconfig";
  const meta = TAB_META[tab];

  const sidebarContent = (
    <div className="flex h-full flex-col justify-between">
      <div className="flex min-h-0 flex-1 flex-col">
        <div className="flex h-15 shrink-0 items-center gap-2.5 px-4">
          <div className="flex h-7 w-7 items-center justify-center rounded-md bg-zinc-900 text-white dark:bg-zinc-100 dark:text-zinc-900">
            <Terminal className="h-3.5 w-3.5" />
          </div>
          <div className="min-w-0">
            <div className="text-sm font-semibold tracking-tight">AGY Tools</div>
            <div className="flex items-center gap-1.5 text-[11px] text-zinc-500 dark:text-zinc-400">
              <span
                className={`h-1.5 w-1.5 rounded-full ${
                  sseConnected ? "bg-emerald-500" : "bg-zinc-400"
                }`}
              />
              {sseConnected ? "实时监听" : sseFailed ? "同步断开" : "连接中…"}
            </div>
          </div>
        </div>

        <nav className="mt-1 flex-1 space-y-3 overflow-y-auto px-2.5 pb-3">
          {navGroups.map((group) => (
            <div key={group.label} className="space-y-0.5">
              <div className="px-2.5 pb-1 pt-1 text-[11px] font-medium tracking-wide text-zinc-500 dark:text-zinc-500">
                {group.label}
              </div>
              {group.items.map(({ id, label, icon: Icon, badge }) => {
                const active = tab === id;
                return (
                  <button
                    key={id}
                    onClick={() => {
                      setTab(id);
                      setMobileNavOpen(false);
                    }}
                    aria-current={active ? "page" : undefined}
                    className={`flex h-9 w-full items-center justify-between rounded-md px-2.5 text-[13px] font-medium transition-colors ${
                      active
                        ? "bg-zinc-900/[0.07] text-zinc-950 dark:bg-white/[0.09] dark:text-white"
                        : "text-zinc-600 hover:bg-zinc-900/[0.04] hover:text-zinc-900 dark:text-zinc-400 dark:hover:bg-white/[0.05] dark:hover:text-zinc-100"
                    }`}
                  >
                    <span className="flex items-center gap-2.5">
                      <Icon className="h-4 w-4 shrink-0 opacity-80" />
                      <span>{label}</span>
                    </span>
                    {badge !== undefined && (
                      <span
                        className={`rounded px-1.5 py-0.5 font-mono text-[11px] tabular-nums ${
                          active
                            ? "bg-zinc-900/10 text-zinc-900 dark:bg-white/15 dark:text-white"
                            : "bg-zinc-900/[0.06] text-zinc-600 dark:bg-white/[0.06] dark:text-zinc-400"
                        }`}
                      >
                        {badge}
                      </span>
                    )}
                  </button>
                );
              })}
            </div>
          ))}
        </nav>
      </div>

      <div className="space-y-2.5 border-t border-zinc-200 p-3 dark:border-white/[0.08]">
        <button
          onClick={() => {
            setTab("accounts");
            setMobileNavOpen(false);
          }}
          title={activeEmail || "点击前往管理账号"}
          className="flex w-full items-center gap-2.5 rounded-lg border border-zinc-200/90 bg-[var(--bg-card)]/80 px-2.5 py-2 text-left transition hover:border-zinc-300 hover:bg-[var(--bg-card)] dark:border-transparent dark:bg-[var(--bg-muted)] dark:hover:border-white/15"
        >
          <span
            className={`h-2 w-2 shrink-0 rounded-full ${
              activeEmail ? "bg-emerald-500" : "bg-zinc-400"
            }`}
          />
          <div className="min-w-0 flex-1">
            <div className="truncate text-xs font-medium text-zinc-900 dark:text-zinc-100">
              {activeEmailPrefix || "未导入账号"}
            </div>
            <div className="truncate font-mono text-[11px] text-zinc-500 dark:text-zinc-400">
              {activeEmail || "点击前往管理账号"}
            </div>
          </div>
        </button>

        {updateInfo?.update_available && (
          <button
            onClick={handleApplyUpdate}
            disabled={updating}
            className="btn-primary h-8 w-full px-3 text-xs"
          >
            <Download className={`h-3.5 w-3.5 ${updating ? "animate-pulse" : ""}`} />
            {updating ? "更新中..." : `更新到 ${updateInfo.tag}`}
          </button>
        )}
        {updateError && (
          <div className="break-all text-xs text-rose-600 dark:text-rose-400">{updateError}</div>
        )}
        {syncError && (
          <div className="break-all text-xs text-rose-600 dark:text-rose-400">
            同步失败：{syncError}
          </div>
        )}

        <div className="flex items-center gap-1.5">
          <button
            onClick={handleManualSync}
            disabled={syncing}
            className="btn-ghost h-8 flex-1 px-2.5 text-xs"
          >
            <RefreshCw className={`h-3.5 w-3.5 ${syncing ? "animate-spin" : ""}`} />
            {syncing ? "同步中" : "同步日志"}
          </button>
          <button
            onClick={() => setDark((d) => !d)}
            title="切换深浅色主题"
            aria-label="切换深浅色主题"
            className="btn-ghost h-8 w-8 shrink-0"
          >
            {dark ? <Sun className="h-4 w-4" /> : <Moon className="h-4 w-4" />}
          </button>
        </div>
      </div>
    </div>
  );

  return (
    <div className="flex min-h-screen">
      <aside className="sticky top-0 hidden h-screen w-52 shrink-0 border-r border-[var(--border-color)] bg-[var(--bg-sidebar)] lg:block">
        {sidebarContent}
      </aside>

      {mobileNavOpen && (
        <div
          className="fixed inset-0 z-50 flex bg-black/50 lg:hidden"
          onClick={() => setMobileNavOpen(false)}
        >
          <div
            className="h-full w-64 bg-[var(--bg-sidebar)] shadow-xl"
            onClick={(e) => e.stopPropagation()}
          >
            {sidebarContent}
          </div>
        </div>
      )}

      <div className="flex min-w-0 flex-1 flex-col">
        <header className="sticky top-0 z-20 border-b border-[var(--border-color)] bg-[var(--bg-header)] backdrop-blur-md">
          <div className="mx-auto flex h-16 max-w-[1360px] items-center justify-between gap-4 px-5 sm:px-6">
            <div className="flex items-center gap-3">
              <button
                onClick={() => setMobileNavOpen(true)}
                aria-label="打开导航菜单"
                className="flex h-9 w-9 items-center justify-center rounded-lg border border-gray-200 text-gray-600 lg:hidden dark:border-white/10 dark:text-gray-300"
              >
                <Menu className="h-4 w-4" />
              </button>
              <div>
                <h1 className="text-lg font-semibold tracking-tight">{meta.title}</h1>
                <p className="hidden text-xs text-gray-500 sm:block dark:text-gray-400">
                  {meta.subtitle}
                </p>
              </div>
            </div>

            {lastUpdated !== null && (
              <div
                className="hidden shrink-0 text-xs text-gray-500 md:block dark:text-gray-400"
                title="统计数据最近一次成功加载的时间"
              >
                更新于 {new Date(lastUpdated).toLocaleTimeString("zh-CN", { hour12: false })}
              </div>
            )}

            {showFilterBar && (
              <div className="hidden items-center gap-1 rounded-lg bg-gray-100 p-1 xl:flex dark:bg-white/[0.06]">
                {RANGES.map(([val, label]) => (
                  <button
                    key={val}
                    onClick={() => {
                      setCustomStart("");
                      setCustomEnd("");
                      setFilter((f) => ({ ...f, range: val }));
                    }}
                    className={`rounded-md px-3 py-1.5 text-xs font-medium transition ${
                      !isCustomRange && filter.range === val
                        ? "bg-white text-gray-900 shadow-xs dark:bg-white/15 dark:text-white"
                        : "text-gray-600 hover:text-gray-900 dark:text-gray-400 dark:hover:text-white"
                    }`}
                  >
                    {label}
                  </button>
                ))}
              </div>
            )}
          </div>
        </header>

        <main className="mx-auto w-full max-w-[1360px] flex-1 space-y-6 px-5 py-6 sm:px-6">
          {loadError && (
            <div
              role="alert"
              className="flex flex-wrap items-center gap-3 rounded-xl border border-rose-200 bg-rose-50 px-4 py-3 text-sm text-rose-700 dark:border-rose-400/30 dark:bg-rose-500/10 dark:text-rose-300"
            >
              <AlertTriangle className="h-4 w-4 shrink-0" />
              <span className="min-w-0 flex-1 break-all">
                统计数据加载失败：{loadError}。当前显示的可能是过期数据。
              </span>
              <button
                onClick={() => setRefreshKey((k) => k + 1)}
                className="rounded-lg bg-rose-600 px-3 py-1.5 text-xs font-medium text-white transition hover:bg-rose-700"
              >
                重试
              </button>
            </div>
          )}
          {(tab === "overview" || tab === "accounts") &&
            vault?.active_email &&
            vault.last_session_email &&
            vault.active_email.toLowerCase() !== vault.last_session_email.toLowerCase() && (
              <div
                role="status"
                className="flex items-start gap-3 rounded-xl border border-amber-200 bg-amber-50 px-4 py-2.5 text-xs text-amber-800 dark:border-amber-400/30 dark:bg-amber-500/10 dark:text-amber-300"
              >
                <AlertTriangle className="mt-0.5 h-4 w-4 shrink-0" />
                <span>
                  最近启动的 agy 会话使用 <b className="font-mono">{vault.last_session_email}</b>
                  ，而当前磁盘凭证是 <b className="font-mono">{vault.active_email}</b>
                  。agy 不会热重载凭证，已在运行的会话需要重启后才会使用新账号。
                </span>
              </div>
            )}
          {sseFailed && (
            <div
              role="status"
              className="flex items-center gap-3 rounded-xl border border-amber-200 bg-amber-50 px-4 py-2.5 text-xs text-amber-800 dark:border-amber-400/30 dark:bg-amber-500/10 dark:text-amber-300"
            >
              <WifiOff className="h-4 w-4 shrink-0" />
              实时同步已断开，数据不会自动更新；浏览器会自动重连，也可以点击侧边栏的“同步日志”手动刷新。
            </div>
          )}
          {showFilterBar && (
            <div className="card flex flex-wrap items-center justify-between gap-3 px-4 py-3">
              <div className="flex flex-wrap items-center gap-2.5">
                <div className="flex items-center gap-1 rounded-lg bg-gray-100 p-1 xl:hidden dark:bg-white/[0.06]">
                  {RANGES.map(([val, label]) => (
                    <button
                      key={val}
                      onClick={() => {
                        setCustomStart("");
                        setCustomEnd("");
                        setFilter((f) => ({ ...f, range: val }));
                      }}
                      className={`rounded-md px-2.5 py-1 text-xs font-medium transition ${
                        !isCustomRange && filter.range === val
                          ? "bg-white text-gray-900 shadow-xs dark:bg-white/15 dark:text-white"
                          : "text-gray-600 dark:text-gray-400"
                      }`}
                    >
                      {label}
                    </button>
                  ))}
                </div>

                <div
                  className={`inline-flex h-9 items-center gap-2 rounded-lg border px-3 text-xs transition ${
                    isCustomRange
                      ? "border-blue-500 bg-blue-50/70 text-blue-700 dark:border-blue-400/60 dark:bg-blue-500/10 dark:text-blue-300"
                      : "border-gray-200 bg-white text-gray-600 dark:border-white/10 dark:bg-white/[0.03] dark:text-gray-300"
                  }`}
                >
                  <CalendarRange className="h-4 w-4 shrink-0 opacity-70" />
                  <input
                    type="date"
                    max={todayIso()}
                    value={customStart}
                    onChange={(e) => applyCustomRange(e.target.value, customEnd)}
                    aria-label="开始日期"
                    className="bg-transparent font-mono text-xs outline-none tabular-nums"
                  />
                  <span className="opacity-50">至</span>
                  <input
                    type="date"
                    max={todayIso()}
                    value={customEnd}
                    onChange={(e) => applyCustomRange(customStart, e.target.value)}
                    aria-label="结束日期"
                    className="bg-transparent font-mono text-xs outline-none tabular-nums"
                  />
                  {isCustomRange && (
                    <button
                      onClick={() => applyCustomRange("", "")}
                      className="rounded p-0.5 hover:bg-blue-500/15"
                      title="清除自定义日期"
                      aria-label="清除自定义日期"
                    >
                      <X className="h-3.5 w-3.5" />
                    </button>
                  )}
                </div>
              </div>

              <div className="flex flex-wrap items-center gap-2.5">
                <select
                  value={filter.project}
                  onChange={(e) => setFilter((f) => ({ ...f, project: e.target.value }))}
                  className="h-9 rounded-lg border border-gray-200 bg-white px-3 text-xs font-medium text-gray-700 outline-none focus:border-blue-500 dark:border-white/10 dark:bg-[#1e222b] dark:text-gray-200"
                >
                  <option value="">全部项目 ({options.projects.length})</option>
                  {options.projects.map((p) => (
                    <option key={p} value={p}>
                      {p}
                    </option>
                  ))}
                </select>

                <select
                  value={filter.model}
                  onChange={(e) => setFilter((f) => ({ ...f, model: e.target.value }))}
                  className="h-9 rounded-lg border border-gray-200 bg-white px-3 text-xs font-medium text-gray-700 outline-none focus:border-blue-500 dark:border-white/10 dark:bg-[#1e222b] dark:text-gray-200"
                >
                  <option value="">全部模型 ({options.models.length})</option>
                  {options.models.map((m) => (
                    <option key={m} value={m}>
                      {m}
                    </option>
                  ))}
                </select>

                <select
                  value={filter.account}
                  onChange={(e) => setFilter((f) => ({ ...f, account: e.target.value }))}
                  className="h-9 rounded-lg border border-gray-200 bg-white px-3 text-xs font-medium text-gray-700 outline-none focus:border-blue-500 dark:border-white/10 dark:bg-[#1e222b] dark:text-gray-200"
                >
                  <option value="">全部账号 ({options.accounts.length})</option>
                  {options.accounts.map((a) => (
                    <option key={a} value={a}>
                      {a}
                    </option>
                  ))}
                  <option value="(unknown)">(历史未记录账号)</option>
                </select>

                {(filter.project || filter.model || filter.account) && (
                  <button
                    onClick={() => setFilter((f) => ({ ...f, project: "", model: "", account: "" }))}
                    className="inline-flex h-9 items-center gap-1 rounded-lg bg-rose-50 px-3 text-xs font-medium text-rose-600 transition hover:bg-rose-100 dark:bg-rose-500/15 dark:text-rose-300"
                  >
                    <X className="h-3.5 w-3.5" />
                    重置筛选
                  </button>
                )}
              </div>
            </div>
          )}

          {tab === "overview" && (
            <OverviewView
              summary={summary}
              prevSummary={prevSummary}
              timeseries={timeseries}
              models={models}
              projects={projects}
              accounts={accounts}
              vault={vault}
              onRefreshVault={loadVault}
              onOpenAccounts={() => setTab("accounts")}
              granularity={granularity}
              onGranularityChange={setGranularity}
              dark={dark}
              loading={loading}
            />
          )}

          {tab === "advisor" && (
            <TokenAdvisorPanel
              mode="global"
              refreshKey={refreshKey}
              onInspectSession={handleInspectSession}
              onOpenCompactConfig={handleOpenCompactConfig}
            />
          )}

          {tab === "accounts" && (
            <AccountsQuotaView
              vault={vault}
              onRefreshVault={loadVault}
              onJumpToAccountStats={handleJumpToAccountStats}
            />
          )}

          {tab === "requests" && (
            <RequestsView
              filter={filter}
              refreshKey={refreshKey}
              onInspectSession={handleInspectSession}
              onFilterChange={(patch) => setFilter((f) => ({ ...f, ...patch }))}
            />
          )}

          {tab === "sessions" && (
            <SessionsView
              filter={filter}
              refreshKey={refreshKey}
              dark={dark}
              initialSessionId={jumpSessionId}
              onClearInitialSession={clearJumpSession}
              onOpenCompactConfig={handleOpenCompactConfig}
            />
          )}

          {tab === "tools" && (
            <ToolsView
              filter={filter}
              refreshKey={refreshKey}
              onInspectSession={handleInspectSession}
            />
          )}

          {tab === "pricing" && (
            <PricingView onPricingUpdated={() => setRefreshKey((k) => k + 1)} />
          )}

          {tab === "statusline" && <StatuslineView />}

          {tab === "agyconfig" && (
            <AgyConfigView
              initialFocus={agyConfigFocus}
              onClearInitialFocus={clearAgyConfigFocus}
            />
          )}
        </main>
      </div>
      <ToastHost />
    </div>
  );
}
