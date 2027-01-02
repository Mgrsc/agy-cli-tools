import { Fragment, useEffect, useMemo, useRef, useState } from "react";
import {
  AlertTriangle,
  ArrowDownWideNarrow,
  ArrowRightLeft,
  BarChart3,
  Check,
  ChevronDown,
  ChevronUp,
  Download,
  Flame,
  LayoutGrid,
  LogIn,
  MoreHorizontal,
  RefreshCw,
  SlidersHorizontal,
  Table2,
  Trash2,
  X,
} from "lucide-react";
import {
  AccountWarmupPlan,
  VaultAccount,
  VaultOverviewResponse,
  WarmupConfigResponse,
  api,
  fmtRelativeTs,
} from "../api";
import { copyText } from "../lib/clipboard";
import { pushToast } from "../lib/toast";
import { ImportAccountModal, OAuthAccountModal } from "../components/quota/AccountModals";
import { QuotaAnalyticsSection } from "../components/quota/QuotaAnalyticsSection";
import {
  WarmupSchedulePanel,
  warmupModeLabel,
  warmupStatusBadge,
} from "../components/quota/WarmupSchedulePanel";
import {
  ImageQuotaRows,
  PoolQuotaRows,
  accountAvailabilityScore,
  clampPct,
  collectPoolColumns,
  compactPoolLabel,
  effectiveGroupPct,
  effectiveImagePct,
  findGroupByColumnKey,
  formatQuotaPct,
  formatResetShort,
  quotaTone,
  tierBadgeClass,
} from "../components/quota/QuotaWidgets";

interface AccountsQuotaViewProps {
  vault: VaultOverviewResponse | null;
  onRefreshVault: () => Promise<void>;
  onJumpToAccountStats: (email: string) => void;
}

type ViewMode = "table" | "cards";
type SortMode = "default" | "quota" | "image" | `pool:${string}`;

const VIEW_MODE_STORAGE_KEY = "agy.accounts.viewMode";
const COUNTDOWN_TICK_MS = 30_000;

function loadInitialViewMode(): ViewMode {
  try {
    const saved = window.localStorage.getItem(VIEW_MODE_STORAGE_KEY);
    if (saved === "cards" || saved === "table") return saved;
  } catch {
    // Storage may be unavailable in restricted contexts
  }
  return "table";
}

function summarizeAccountPools(acc: VaultAccount): string {
  const q = acc.quota;
  if (!q || q.groups.length === 0) return "";
  return q.groups
    .slice(0, 2)
    .map((g) => {
      const pct = effectiveGroupPct(g);
      return pct === null ? "" : `${compactPoolLabel(g.display_name)} ${formatQuotaPct(pct)}`;
    })
    .filter(Boolean)
    .join(" · ");
}

function WarmupSwitch({
  checked,
  disabled,
  compact = false,
  onToggle,
}: {
  checked: boolean;
  disabled?: boolean;
  compact?: boolean;
  onToggle: () => void;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      disabled={disabled}
      onClick={onToggle}
      title={checked ? "自动预热已开启：按预热策略检查并点亮满额 5h 窗口（点击关闭）" : "自动预热已关闭（点击开启）"}
      className="inline-flex items-center gap-1.5 text-[11px] text-zinc-500 transition hover:text-zinc-900 disabled:opacity-50 dark:text-zinc-400 dark:hover:text-zinc-100"
    >
      <span
        className={`relative inline-flex h-4 w-7 shrink-0 items-center rounded-full transition-colors ${
          checked ? "bg-amber-500" : "bg-zinc-300 dark:bg-white/15"
        }`}
      >
        <span
          className={`inline-block h-3 w-3 transform rounded-full bg-white shadow-2xs transition-transform ${
            checked ? "translate-x-3.5" : "translate-x-0.5"
          }`}
        />
      </span>
      <span className={checked ? "font-medium text-amber-600 dark:text-amber-400" : ""}>
        {checked ? (compact ? "预热开" : "自动预热") : "预热关"}
      </span>
    </button>
  );
}

function ModelDetailGrid({ acc, nowMs }: { acc: VaultAccount; nowMs: number }) {
  const q = acc.quota;
  if (!q) return null;

  return (
    <div className="space-y-3">
      {q.last_error && (
        <div className="flex items-start gap-2 rounded-lg border border-rose-500/25 bg-rose-50 px-3 py-2 text-xs text-rose-700 dark:bg-rose-500/10 dark:text-rose-300">
          <AlertTriangle className="mt-0.5 h-3.5 w-3.5 shrink-0" />
          <span className="break-all">
            {q.http_status ? `HTTP ${q.http_status} · ` : ""}
            {q.last_error}
          </span>
        </div>
      )}

      {q.models.length > 0 && (
        <div>
          <div className="mb-2 flex items-center justify-between text-xs text-zinc-500 dark:text-zinc-400">
            <span className="font-medium">全部模型剩余额度明细</span>
            <span className="font-mono">{q.models.length} 个模型</span>
          </div>
          <div className="grid max-h-60 grid-cols-1 gap-1.5 overflow-y-auto sm:grid-cols-2 lg:grid-cols-3">
            {q.models.map((m) => {
              const pct = clampPct(m.remaining_fraction * 100);
              const tone = quotaTone(pct);
              const rst = formatResetShort(m.reset_time, nowMs);
              return (
                <div
                  key={m.name}
                  title={`${m.display_name} (${m.name})`}
                  className="flex items-center justify-between gap-2.5 rounded-md border border-zinc-200/80 bg-white px-2.5 py-1.5 text-xs dark:border-white/[0.06] dark:bg-[#141519]"
                >
                  <div className="min-w-0 flex-1">
                    <div className="truncate font-medium text-zinc-800 dark:text-zinc-200">
                      {m.display_name}
                    </div>
                    <div className="mt-1 flex items-center gap-2">
                      <div className={`h-1 flex-1 overflow-hidden rounded-full ${tone.track}`}>
                        <div
                          className={`h-full rounded-full ${tone.bar}`}
                          style={{ width: `${pct}%` }}
                        />
                      </div>
                      <span className="shrink-0 font-mono text-[11px] text-zinc-400">
                        {rst || (pct >= 99.5 ? "满额" : "—")}
                      </span>
                    </div>
                  </div>
                  <span className={`shrink-0 font-mono text-xs font-semibold tabular-nums ${tone.text}`}>
                    {formatQuotaPct(pct)}
                  </span>
                </div>
              );
            })}
          </div>
        </div>
      )}
    </div>
  );
}

export function AccountsQuotaView({
  vault,
  onRefreshVault,
  onJumpToAccountStats,
}: AccountsQuotaViewProps) {
  const [viewMode, setViewMode] = useState<ViewMode>(loadInitialViewMode);
  const [sortMode, setSortMode] = useState<SortMode>("default");
  const [nowMs, setNowMs] = useState(() => Date.now());
  const [refreshingAll, setRefreshingAll] = useState(false);
  const [refreshingId, setRefreshingId] = useState<string | null>(null);
  const [switchingId, setSwitchingId] = useState<string | null>(null);
  const [togglingWarmupId, setTogglingWarmupId] = useState<string | null>(null);
  const [batchWarmupBusy, setBatchWarmupBusy] = useState(false);
  const [warmingUp, setWarmingUp] = useState(false);
  const [importing, setImporting] = useState(false);
  const [modal, setModal] = useState<"import" | "oauth" | null>(null);
  const [oauthUrl, setOauthUrl] = useState<string | null>(null);
  const [oauthCallbackInput, setOauthCallbackInput] = useState("");
  const [submittingOauthCallback, setSubmittingOauthCallback] = useState(false);
  const [startingOauth, setStartingOauth] = useState(false);
  const [copiedOauth, setCopiedOauth] = useState(false);
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);
  const [rowMenu, setRowMenu] = useState<{
    accId: string;
    top?: number;
    bottom?: number;
    right: number;
  } | null>(null);
  const rowMenuRef = useRef<HTMLDivElement | null>(null);
  const [expandedModels, setExpandedModels] = useState<Record<string, boolean>>({});
  const [notice, setNotice] = useState<{ kind: "ok" | "err"; text: string } | null>(null);
  const [warmupData, setWarmupData] = useState<WarmupConfigResponse | null>(null);
  const [showWarmupPanel, setShowWarmupPanel] = useState(false);

  useEffect(() => {
    let active = true;
    api
      .vaultWarmupConfig()
      .then((res) => {
        if (active) setWarmupData(res);
      })
      .catch(() => {});
    return () => {
      active = false;
    };
  }, [vault]);

  const warmupPlanByAccount = useMemo(() => {
    const map = new Map<string, AccountWarmupPlan>();
    if (!warmupData) return map;
    for (const item of warmupData.plan.accounts) {
      map.set(item.account_id, item);
    }
    return map;
  }, [warmupData]);

  useEffect(() => {
    const id = window.setInterval(() => setNowMs(Date.now()), COUNTDOWN_TICK_MS);
    return () => window.clearInterval(id);
  }, []);

  useEffect(() => {
    if (!rowMenu) return;
    const closeMenu = () => {
      setRowMenu(null);
      setConfirmDeleteId(null);
    };
    const onPointerDown = (e: MouseEvent) => {
      const target = e.target as HTMLElement | null;
      if (rowMenuRef.current?.contains(target)) return;
      if (target?.closest("[data-row-menu-trigger]")) return;
      closeMenu();
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") closeMenu();
    };
    window.addEventListener("mousedown", onPointerDown);
    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("scroll", closeMenu, true);
    window.addEventListener("resize", closeMenu);
    return () => {
      window.removeEventListener("mousedown", onPointerDown);
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("scroll", closeMenu, true);
      window.removeEventListener("resize", closeMenu);
    };
  }, [rowMenu]);

  const changeViewMode = (mode: ViewMode) => {
    setViewMode(mode);
    setRowMenu(null);
    setConfirmDeleteId(null);
    try {
      window.localStorage.setItem(VIEW_MODE_STORAGE_KEY, mode);
    } catch {
      // Ignore storage persistence errors
    }
  };

  const toggleRowMenu = (accId: string, trigger: HTMLButtonElement) => {
    if (rowMenu?.accId === accId) {
      setRowMenu(null);
      setConfirmDeleteId(null);
      return;
    }
    const rect = trigger.getBoundingClientRect();
    const openUp = window.innerHeight - rect.bottom < 140;
    const right = Math.max(8, window.innerWidth - rect.right);
    setConfirmDeleteId(null);
    setRowMenu(
      openUp
        ? { accId, bottom: Math.max(8, window.innerHeight - rect.top + 6), right }
        : { accId, top: rect.bottom + 6, right }
    );
  };

  const accounts = vault?.accounts ?? [];
  const summary = vault?.summary;
  const poolColumns = useMemo(() => collectPoolColumns(accounts), [accounts]);
  const errorCount = useMemo(
    () => accounts.filter((a) => Boolean(a.quota?.last_error)).length,
    [accounts]
  );
  const warmupCount = summary?.auto_warmup_count ?? accounts.filter((a) => a.auto_warmup).length;

  const sortedAccounts = useMemo(() => {
    const list = [...accounts];
    const compareRecent = (a: VaultAccount, b: VaultAccount) =>
      (b.last_used_at ?? b.created_at) - (a.last_used_at ?? a.created_at);

    if (sortMode === "default") {
      return list.sort((a, b) => {
        if (a.is_active !== b.is_active) return a.is_active ? -1 : 1;
        return compareRecent(a, b);
      });
    }
    if (sortMode === "quota") {
      return list.sort((a, b) => {
        const diff = accountAvailabilityScore(b) - accountAvailabilityScore(a);
        if (Math.abs(diff) > 0.01) return diff;
        return compareRecent(a, b);
      });
    }
    if (sortMode === "image") {
      return list.sort((a, b) => {
        const pa = effectiveImagePct(a.quota?.image_models) ?? -1;
        const pb = effectiveImagePct(b.quota?.image_models) ?? -1;
        if (Math.abs(pb - pa) > 0.01) return pb - pa;
        return accountAvailabilityScore(b) - accountAvailabilityScore(a);
      });
    }
    if (sortMode.startsWith("pool:")) {
      const colKey = sortMode.slice("pool:".length);
      return list.sort((a, b) => {
        const ga = a.quota ? findGroupByColumnKey(a.quota.groups, colKey) : undefined;
        const gb = b.quota ? findGroupByColumnKey(b.quota.groups, colKey) : undefined;
        const pa = effectiveGroupPct(ga) ?? -1;
        const pb = effectiveGroupPct(gb) ?? -1;
        if (Math.abs(pb - pa) > 0.01) return pb - pa;
        return accountAvailabilityScore(b) - accountAvailabilityScore(a);
      });
    }
    return list;
  }, [accounts, sortMode]);

  const showToast = (kind: "ok" | "err", text: string) => {
    setNotice({ kind, text });
    pushToast(kind === "ok" ? "ok" : "error", text);
  };

  const toggleExpanded = (id: string) => {
    setExpandedModels((prev) => ({ ...prev, [id]: !prev[id] }));
  };

  const toggleColumnSort = (target: SortMode) => {
    setSortMode((prev) => (prev === target ? "default" : target));
  };

  const handleRefreshAll = async () => {
    setRefreshingAll(true);
    try {
      const res = await api.vaultRefresh();
      await onRefreshVault();
      const failed = res.outcomes.filter((o) => !o.ok).length;
      if (failed > 0) {
        showToast("err", `已刷新 ${res.outcomes.length} 个账号，其中 ${failed} 个出现异常`);
      } else {
        showToast("ok", `已刷新全部 ${res.outcomes.length} 个账号的实时配额`);
      }
    } catch (e) {
      showToast("err", `刷新失败：${(e as Error).message}`);
    } finally {
      setRefreshingAll(false);
    }
  };

  const handleRefreshOne = async (acc: VaultAccount) => {
    setRefreshingId(acc.id);
    try {
      const res = await api.vaultRefresh(acc.id);
      await onRefreshVault();
      const first = res.outcomes[0];
      if (first && !first.ok) {
        showToast("err", `${acc.email} 刷新异常：${first.error}`);
      } else {
        showToast("ok", `已更新 ${acc.email} 的实时额度`);
      }
    } catch (e) {
      showToast("err", `刷新失败：${(e as Error).message}`);
    } finally {
      setRefreshingId(null);
    }
  };

  const handleImportCurrent = async () => {
    setImporting(true);
    try {
      const res = await api.vaultImport();
      setModal(null);
      await onRefreshVault();
      showToast("ok", `已导入当前 agy 账号：${res.email}`);
    } catch (e) {
      showToast("err", `导入失败：${(e as Error).message}`);
    } finally {
      setImporting(false);
    }
  };

  const startOAuthSession = async () => {
    setStartingOauth(true);
    try {
      const res = await api.vaultOAuthStart();
      setOauthUrl(res.auth_url);
      setCopiedOauth(false);
    } catch (e) {
      showToast("err", `启动 OAuth 失败：${(e as Error).message}`);
    } finally {
      setStartingOauth(false);
    }
  };

  const handleOpenOAuthModal = () => {
    setModal("oauth");
    setOauthCallbackInput("");
    setOauthUrl(null);
    if (vault?.oauth_configured) {
      void startOAuthSession();
    }
  };

  const handleCopyOAuthUrl = async () => {
    if (!oauthUrl) return;
    if (await copyText(oauthUrl)) {
      setCopiedOauth(true);
      setTimeout(() => setCopiedOauth(false), 1800);
    } else {
      showToast("err", "复制失败，请手动选中链接复制");
    }
  };

  const handleSubmitOAuthCallback = async () => {
    if (!oauthCallbackInput.trim()) return;
    setSubmittingOauthCallback(true);
    try {
      const res = await api.vaultOAuthCallback(oauthCallbackInput.trim());
      setModal(null);
      setOauthCallbackInput("");
      await onRefreshVault();
      showToast("ok", `OAuth 登录成功并已入库：${res.email}`);
    } catch (e) {
      showToast("err", `OAuth 回调完成失败：${(e as Error).message}`);
    } finally {
      setSubmittingOauthCallback(false);
    }
  };

  const handleSwitch = async (acc: VaultAccount) => {
    setSwitchingId(acc.id);
    try {
      await api.vaultSwitch(acc.id);
      await onRefreshVault();
      showToast("ok", `已切换 agy CLI 账号至 ${acc.email}`);
    } catch (e) {
      showToast("err", `切换失败：${(e as Error).message}`);
    } finally {
      setSwitchingId(null);
    }
  };

  const handleToggleWarmup = async (acc: VaultAccount) => {
    setTogglingWarmupId(acc.id);
    try {
      const next = !acc.auto_warmup;
      await api.vaultPatch(acc.id, { auto_warmup: next });
      await onRefreshVault();
      showToast("ok", `${acc.email} 已${next ? "开启" : "关闭"}自动预热`);
    } catch (e) {
      showToast("err", `更新预热开关失败：${(e as Error).message}`);
    } finally {
      setTogglingWarmupId(null);
    }
  };

  const handleToggleAllWarmup = async () => {
    if (accounts.length === 0) return;
    const enable = warmupCount === 0;
    setBatchWarmupBusy(true);
    try {
      const targets = accounts.filter((a) => a.auto_warmup !== enable);
      await Promise.all(targets.map((a) => api.vaultPatch(a.id, { auto_warmup: enable })));
      await onRefreshVault();
      showToast("ok", enable ? `已为全部 ${accounts.length} 个账号开启自动预热` : "已关闭全部账号的自动预热");
    } catch (e) {
      showToast("err", `批量更新预热开关失败：${(e as Error).message}`);
    } finally {
      setBatchWarmupBusy(false);
    }
  };

  const handleDelete = async (acc: VaultAccount) => {
    try {
      await api.vaultDelete(acc.id);
      setConfirmDeleteId(null);
      setRowMenu(null);
      await onRefreshVault();
      showToast("ok", `已移除账号 ${acc.email}`);
    } catch (e) {
      showToast("err", `删除失败：${(e as Error).message}`);
    }
  };

  const handleTriggerWarmup = async () => {
    setWarmingUp(true);
    try {
      const res = await api.vaultWarmup();
      await onRefreshVault();
      if (res.events.length === 0) {
        showToast("ok", "当前开启自动预热的账号均已计时或无需预热");
      } else {
        const okCount = res.events.filter((e) => e.triggered).length;
        showToast("ok", `预热检查完成：成功点亮 ${okCount}/${res.events.length} 个 5h 窗口`);
      }
    } catch (e) {
      showToast("err", `预热失败：${(e as Error).message}`);
    } finally {
      setWarmingUp(false);
    }
  };

  const recommendedAcc =
    summary?.recommended_id &&
    accounts.length > 1 &&
    summary.recommended_email &&
    summary.recommended_email.toLowerCase() !== (summary.active_email || "").toLowerCase()
      ? accounts.find((a) => a.id === summary.recommended_id)
      : undefined;

  const recommendedSummary = recommendedAcc ? summarizeAccountPools(recommendedAcc) : "";
  const totalTableCols = poolColumns.length + 3;
  const isTwoPoolLayout = poolColumns.length === 2;
  const activeMenuAccount = rowMenu ? accounts.find((a) => a.id === rowMenu.accId) ?? null : null;

  return (
    <div className="space-y-4">
      {notice && (
        <div
          className={`flex items-center justify-between gap-3 rounded-lg border px-3.5 py-2.5 text-xs ${
            notice.kind === "ok"
              ? "border-emerald-500/30 bg-emerald-50 text-emerald-700 dark:bg-emerald-500/10 dark:text-emerald-300"
              : "border-rose-500/30 bg-rose-50 text-rose-700 dark:bg-rose-500/10 dark:text-rose-300"
          }`}
        >
          <span>{notice.text}</span>
          <button onClick={() => setNotice(null)} className="opacity-70 hover:opacity-100">
            <X className="h-3.5 w-3.5" />
          </button>
        </div>
      )}

      <div className="card flex flex-wrap items-center justify-between gap-3 px-4 py-3">
        <div className="flex flex-wrap items-center gap-3 text-xs">
          <div className="flex items-center gap-2">
            <span className="text-sm font-semibold text-zinc-900 dark:text-zinc-100">
              {accounts.length} 个账号
            </span>
            {errorCount > 0 && (
              <span className="inline-flex items-center gap-1 rounded bg-rose-50 px-1.5 py-0.5 font-medium text-rose-600 dark:bg-rose-500/15 dark:text-rose-300">
                <AlertTriangle className="h-3 w-3" />
                {errorCount} 异常
              </span>
            )}
          </div>

          {recommendedAcc && (
            <div className="flex flex-wrap items-center gap-2 border-l border-zinc-200 pl-3 dark:border-white/10">
              <span className="text-zinc-500 dark:text-zinc-400">
                余量最充裕：
                <strong className="font-mono font-medium text-zinc-900 dark:text-zinc-100">
                  {recommendedAcc.email}
                </strong>
                {recommendedSummary && (
                  <span className="ml-1 hidden font-mono text-[11px] text-zinc-400 xl:inline">
                    ({recommendedSummary})
                  </span>
                )}
              </span>
              <button
                onClick={() => handleSwitch(recommendedAcc)}
                disabled={switchingId === recommendedAcc.id}
                className="btn-ghost h-6 px-2 text-[11px]"
              >
                <ArrowRightLeft className="h-3 w-3" />
                切换
              </button>
            </div>
          )}
        </div>

        <div className="flex flex-wrap items-center gap-1.5">
          {accounts.length > 1 && (
            <div className="inline-flex rounded-md border border-zinc-200 bg-zinc-50 p-0.5 dark:border-white/10 dark:bg-white/[0.03]">
              <button
                onClick={() => setSortMode("default")}
                className={`h-7 rounded px-2 text-xs font-medium transition ${
                  sortMode === "default"
                    ? "bg-white text-zinc-900 shadow-2xs dark:bg-white/12 dark:text-white"
                    : "text-zinc-500 hover:text-zinc-900 dark:text-zinc-400"
                }`}
              >
                当前优先
              </button>
              <button
                onClick={() => setSortMode("quota")}
                className={`inline-flex h-7 items-center gap-1 rounded px-2 text-xs font-medium transition ${
                  sortMode === "quota"
                    ? "bg-white text-zinc-900 shadow-2xs dark:bg-white/12 dark:text-white"
                    : "text-zinc-500 hover:text-zinc-900 dark:text-zinc-400"
                }`}
              >
                <ArrowDownWideNarrow className="h-3 w-3" />
                余量最高
              </button>
            </div>
          )}

          <div className="inline-flex rounded-md border border-zinc-200 bg-zinc-50 p-0.5 dark:border-white/10 dark:bg-white/[0.03]">
            <button
              onClick={() => changeViewMode("table")}
              title="列表视图"
              className={`inline-flex h-7 items-center gap-1 rounded px-2 text-xs font-medium transition ${
                viewMode === "table"
                  ? "bg-white text-zinc-900 shadow-2xs dark:bg-white/12 dark:text-white"
                  : "text-zinc-500 hover:text-zinc-900 dark:text-zinc-400"
              }`}
            >
              <Table2 className="h-3.5 w-3.5" />
              列表
            </button>
            <button
              onClick={() => changeViewMode("cards")}
              title="卡片视图"
              className={`inline-flex h-7 items-center gap-1 rounded px-2 text-xs font-medium transition ${
                viewMode === "cards"
                  ? "bg-white text-zinc-900 shadow-2xs dark:bg-white/12 dark:text-white"
                  : "text-zinc-500 hover:text-zinc-900 dark:text-zinc-400"
              }`}
            >
              <LayoutGrid className="h-3.5 w-3.5" />
              卡片
            </button>
          </div>

          {accounts.length > 0 && (
            <div className="inline-flex items-center overflow-hidden rounded-md border border-zinc-200 dark:border-white/10">
              <button
                onClick={handleToggleAllWarmup}
                disabled={batchWarmupBusy}
                title={warmupCount > 0 ? "关闭全部账号的自动预热" : "开启全部账号的自动预热"}
                className="inline-flex h-8 items-center gap-1 bg-white px-2.5 text-xs font-medium text-zinc-700 transition hover:bg-zinc-50 disabled:opacity-50 dark:bg-[#141519] dark:text-zinc-200 dark:hover:bg-white/[0.06]"
              >
                <Flame className={`h-3.5 w-3.5 ${warmupCount > 0 ? "text-amber-500" : "text-zinc-400"}`} />
                {warmupCount > 0 ? `关闭预热 (${warmupCount})` : "全部预热"}
              </button>
              {warmupCount > 0 && (
                <button
                  onClick={handleTriggerWarmup}
                  disabled={warmingUp}
                  title="强制立即检查已开启自动预热的账号并点亮满额 5h 窗口（绕过锁窗）"
                  className="inline-flex h-8 items-center gap-1 border-l border-zinc-200 bg-zinc-50 px-2.5 text-xs font-medium text-zinc-700 transition hover:bg-zinc-100 disabled:opacity-50 dark:border-white/10 dark:bg-white/[0.04] dark:text-zinc-200 dark:hover:bg-white/[0.08]"
                >
                  {warmingUp ? "预热中…" : "立即执行"}
                </button>
              )}
              <button
                onClick={() => setShowWarmupPanel((v) => !v)}
                title="配置预热策略与查看作息排期"
                className={`inline-flex h-8 items-center gap-1 border-l border-zinc-200 px-2.5 text-xs font-medium transition dark:border-white/10 ${
                  showWarmupPanel
                    ? "bg-indigo-50 text-indigo-700 dark:bg-indigo-500/15 dark:text-indigo-300"
                    : "bg-white text-zinc-600 hover:bg-zinc-50 dark:bg-[#141519] dark:text-zinc-300 dark:hover:bg-white/[0.06]"
                }`}
              >
                <SlidersHorizontal className="h-3.5 w-3.5" />
                {warmupData ? warmupModeLabel(warmupData.config.mode) : "预热策略"}
              </button>
            </div>
          )}

          <button onClick={() => setModal("import")} className="btn-ghost h-8 px-2.5 text-xs">
            <Download className="h-3.5 w-3.5" />
            导入本机
          </button>

          <button onClick={handleOpenOAuthModal} className="btn-ghost h-8 px-2.5 text-xs">
            <LogIn className="h-3.5 w-3.5" />
            OAuth
          </button>

          <button
            onClick={handleRefreshAll}
            disabled={refreshingAll || accounts.length === 0}
            className="btn-primary h-8 px-3 text-xs"
          >
            <RefreshCw className={`h-3.5 w-3.5 ${refreshingAll ? "animate-spin" : ""}`} />
            {refreshingAll ? "刷新中…" : "刷新全部"}
          </button>
        </div>
      </div>

      {showWarmupPanel && (
        <WarmupSchedulePanel externalData={warmupData} onUpdated={setWarmupData} />
      )}

      {sortedAccounts.length === 0 ? (
        <div className="card flex flex-col items-center justify-center px-6 py-14 text-center">
          <h3 className="text-sm font-semibold">还没有保存任何 agy CLI 账号</h3>
          <p className="mt-1.5 max-w-md text-xs text-zinc-500 dark:text-zinc-400">
            导入当前本机已登录的 <code className="font-mono">agy</code> 账号，或通过 Google OAuth
            添加多个账号进行实时配额监控与一键切换。
          </p>
          <div className="mt-5 flex items-center gap-2.5">
            <button onClick={() => setModal("import")} className="btn-primary h-9 px-4 text-xs">
              <Download className="h-3.5 w-3.5" />
              导入当前 agy 账号
            </button>
            <button onClick={handleOpenOAuthModal} className="btn-ghost h-9 px-4 text-xs">
              <LogIn className="h-3.5 w-3.5" />
              OAuth 添加新号
            </button>
          </div>
        </div>
      ) : viewMode === "table" ? (
        <div className="card overflow-hidden">
          <div className="overflow-x-auto">
            <table
              className={`w-full border-collapse text-left text-sm ${
                isTwoPoolLayout ? "min-w-[940px] table-fixed" : "min-w-[960px]"
              }`}
            >
              <thead>
                <tr className="border-b border-zinc-200 bg-zinc-50/80 text-xs font-medium text-zinc-500 dark:border-white/[0.08] dark:bg-white/[0.02] dark:text-zinc-400">
                  <th className={`${isTwoPoolLayout ? "w-[28%]" : "min-w-[230px]"} px-3 py-2.5`}>
                    账号
                  </th>
                  {poolColumns.map((col) => {
                    const colSort: SortMode = `pool:${col.key}`;
                    const activeSort = sortMode === colSort;
                    return (
                      <th
                        key={col.key}
                        className={`${isTwoPoolLayout ? "w-[20%]" : "min-w-[170px]"} px-2.5 py-2.5`}
                      >
                        <button
                          onClick={() => toggleColumnSort(colSort)}
                          title={`按 ${col.label} 可用余量排序`}
                          className={`inline-flex items-center gap-1 transition hover:text-zinc-900 dark:hover:text-zinc-100 ${
                            activeSort ? "font-semibold text-zinc-900 dark:text-white" : ""
                          }`}
                        >
                          <span>{col.label}</span>
                          <ArrowDownWideNarrow
                            className={`h-3 w-3 ${activeSort ? "opacity-100" : "opacity-35"}`}
                          />
                        </button>
                      </th>
                    );
                  })}
                  <th className={`${isTwoPoolLayout ? "w-[13%]" : "min-w-[120px]"} px-2.5 py-2.5`}>
                    <button
                      onClick={() => toggleColumnSort("image")}
                      title="按共享图片生成剩余额度排序"
                      className={`inline-flex items-center gap-1 transition hover:text-zinc-900 dark:hover:text-zinc-100 ${
                        sortMode === "image" ? "font-semibold text-zinc-900 dark:text-white" : ""
                      }`}
                    >
                      <span>图片额度</span>
                      <ArrowDownWideNarrow
                        className={`h-3 w-3 ${sortMode === "image" ? "opacity-100" : "opacity-35"}`}
                      />
                    </button>
                  </th>
                  <th
                    className={`${isTwoPoolLayout ? "w-[19%]" : "min-w-[180px]"} px-3 py-2.5 text-right`}
                  >
                    操作
                  </th>
                </tr>
              </thead>
              <tbody className="divide-y divide-zinc-100 dark:divide-white/[0.06]">
                {sortedAccounts.map((acc) => {
                  const q = acc.quota;
                  const isRefreshing = refreshingId === acc.id;
                  const isSwitching = switchingId === acc.id;
                  const isExpanded = !!expandedModels[acc.id];
                  const isMenuOpen = rowMenu?.accId === acc.id;
                  const canExpand = Boolean(q && (q.models.length > 0 || q.last_error));

                  return (
                    <Fragment key={acc.id}>
                      <tr
                        className={`align-middle transition-colors ${
                          acc.is_active
                            ? "bg-emerald-500/[0.04] dark:bg-emerald-500/[0.06]"
                            : "hover:bg-zinc-50/70 dark:hover:bg-white/[0.02]"
                        }`}
                      >
                        <td className="px-3 py-2.5">
                          <div className="space-y-1.5">
                            <div className="flex items-center gap-1.5">
                              {acc.is_active && (
                                <span
                                  className="h-2 w-2 shrink-0 rounded-full bg-emerald-500"
                                  title="当前激活账号"
                                />
                              )}
                              <span
                                className="min-w-0 truncate text-[13px] font-medium text-zinc-900 dark:text-zinc-100"
                                title={acc.email}
                              >
                                {acc.email}
                              </span>
                              <span
                                className={`shrink-0 rounded px-1.5 py-0.5 font-mono text-[10px] font-semibold leading-none ${tierBadgeClass(
                                  q?.subscription_tier
                                )}`}
                              >
                                {q?.subscription_tier || "—"}
                              </span>
                            </div>

                            <div className="flex flex-wrap items-center gap-2 text-[11px] text-zinc-500 dark:text-zinc-400">
                              <span className="font-mono">{fmtRelativeTs(q?.fetched_at)}</span>
                              <WarmupSwitch
                                checked={acc.auto_warmup}
                                disabled={togglingWarmupId === acc.id}
                                compact
                                onToggle={() => handleToggleWarmup(acc)}
                              />
                              {acc.auto_warmup && warmupData && (() => {
                                const wp = warmupPlanByAccount.get(acc.id);
                                if (!wp) return null;
                                const badge = warmupStatusBadge(wp, warmupData.plan.timezone_offset_minutes);
                                return (
                                  <span
                                    title={badge.title}
                                    className={`rounded px-1.5 py-0.5 font-mono text-[10px] font-medium leading-none ${badge.cls}`}
                                  >
                                    {badge.label}
                                  </span>
                                );
                              })()}
                            </div>

                            {q?.last_error && (
                              <button
                                onClick={() => toggleExpanded(acc.id)}
                                title={q.last_error}
                                className="inline-flex max-w-full items-center gap-1 rounded bg-rose-50 px-1.5 py-0.5 text-[11px] text-rose-600 hover:bg-rose-100 dark:bg-rose-500/15 dark:text-rose-300"
                              >
                                <AlertTriangle className="h-3 w-3 shrink-0" />
                                <span className="truncate">
                                  {q.http_status ? `HTTP ${q.http_status} · ` : ""}
                                  {q.last_error}
                                </span>
                              </button>
                            )}
                          </div>
                        </td>

                        {poolColumns.map((col) => {
                          const group = q ? findGroupByColumnKey(q.groups, col.key) : undefined;
                          return (
                            <td key={col.key} className="px-2.5 py-2.5">
                              {group ? (
                                <PoolQuotaRows group={group} nowMs={nowMs} compact />
                              ) : !q ? (
                                <span className="text-xs text-zinc-400">未刷新</span>
                              ) : (
                                <span className="font-mono text-xs text-zinc-400">—</span>
                              )}
                            </td>
                          );
                        })}

                        <td className="px-2.5 py-2.5">
                          {q && q.image_models.length > 0 ? (
                            <ImageQuotaRows models={q.image_models} nowMs={nowMs} compact />
                          ) : !q ? (
                            <span className="text-xs text-zinc-400">未刷新</span>
                          ) : (
                            <span className="font-mono text-xs text-zinc-400">—</span>
                          )}
                        </td>

                        <td className="whitespace-nowrap px-3 py-2.5 text-right">
                          <div className="inline-flex items-center justify-end gap-1">
                            {acc.is_active ? (
                              <span className="inline-flex h-7 items-center gap-1 rounded-md bg-emerald-50 px-2 text-xs font-medium text-emerald-700 dark:bg-emerald-500/15 dark:text-emerald-300">
                                <Check className="h-3.5 w-3.5" />
                                使用中
                              </span>
                            ) : (
                              <button
                                onClick={() => handleSwitch(acc)}
                                disabled={isSwitching}
                                title="切换 agy CLI 当前激活账号"
                                className="btn-primary h-7 px-2.5 text-xs"
                              >
                                <ArrowRightLeft className="h-3 w-3" />
                                {isSwitching ? "切换中" : "切换"}
                              </button>
                            )}

                            <button
                              onClick={() => handleRefreshOne(acc)}
                              disabled={isRefreshing}
                              title="刷新实时额度"
                              aria-label="刷新实时额度"
                              className="btn-ghost h-7 w-7 p-0 text-zinc-500 dark:text-zinc-400"
                            >
                              <RefreshCw className={`h-3.5 w-3.5 ${isRefreshing ? "animate-spin" : ""}`} />
                            </button>

                            <button
                              onClick={() => toggleExpanded(acc.id)}
                              disabled={!canExpand}
                              title={
                                canExpand
                                  ? isExpanded
                                    ? "收起全部模型明细"
                                    : `展开全部模型明细 (${q?.models.length ?? 0})`
                                  : "暂无模型明细"
                              }
                              aria-label={isExpanded ? "收起全部模型明细" : "展开全部模型明细"}
                              className="btn-ghost h-7 w-7 p-0 text-zinc-500 dark:text-zinc-400"
                            >
                              {isExpanded ? (
                                <ChevronUp className="h-3.5 w-3.5" />
                              ) : (
                                <ChevronDown className="h-3.5 w-3.5" />
                              )}
                            </button>

                            <button
                              type="button"
                              data-row-menu-trigger="true"
                              aria-haspopup="menu"
                              aria-expanded={isMenuOpen}
                              aria-label="更多操作"
                              title="更多操作（账单 / 移除）"
                              onClick={(e) => toggleRowMenu(acc.id, e.currentTarget)}
                              className={`btn-ghost h-7 w-7 p-0 ${
                                isMenuOpen
                                  ? "bg-zinc-100 text-zinc-900 dark:bg-white/10 dark:text-white"
                                  : "text-zinc-500 dark:text-zinc-400"
                              }`}
                            >
                              <MoreHorizontal className="h-3.5 w-3.5" />
                            </button>
                          </div>
                        </td>
                      </tr>

                      {isExpanded && (
                        <tr className="bg-zinc-50/70 dark:bg-white/[0.015]">
                          <td colSpan={totalTableCols} className="px-4 py-3.5">
                            <ModelDetailGrid acc={acc} nowMs={nowMs} />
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
      ) : (
        <div className="grid grid-cols-1 gap-4 xl:grid-cols-2">
          {sortedAccounts.map((acc) => {
            const q = acc.quota;
            const isConfirmDelete = confirmDeleteId === acc.id;
            const isRefreshing = refreshingId === acc.id;
            const isSwitching = switchingId === acc.id;
            const isExpanded = !!expandedModels[acc.id];
            const canExpand = Boolean(q && (q.models.length > 0 || q.last_error));

            return (
              <div
                key={acc.id}
                className={`card flex flex-col justify-between p-4 ${
                  acc.is_active ? "ring-1 ring-emerald-500/40" : ""
                }`}
              >
                <div className="space-y-3.5">
                  <div className="flex items-start justify-between gap-3">
                    <div className="min-w-0 space-y-1">
                      <div className="flex items-center gap-1.5">
                        {acc.is_active && (
                          <span className="h-2 w-2 shrink-0 rounded-full bg-emerald-500" />
                        )}
                        <span
                          className="truncate text-sm font-medium text-zinc-900 dark:text-zinc-100"
                          title={acc.email}
                        >
                          {acc.email}
                        </span>
                        <span
                          className={`shrink-0 rounded px-1.5 py-0.5 font-mono text-[10px] font-semibold leading-none ${tierBadgeClass(
                            q?.subscription_tier
                          )}`}
                        >
                          {q?.subscription_tier || "—"}
                        </span>
                      </div>
                      <div className="flex flex-wrap items-center gap-2.5 text-[11px] text-zinc-500 dark:text-zinc-400">
                        <span className="font-mono">{fmtRelativeTs(q?.fetched_at)}</span>
                        <WarmupSwitch
                          checked={acc.auto_warmup}
                          disabled={togglingWarmupId === acc.id}
                          onToggle={() => handleToggleWarmup(acc)}
                        />
                        {acc.auto_warmup && warmupData && (() => {
                          const wp = warmupPlanByAccount.get(acc.id);
                          if (!wp) return null;
                          const badge = warmupStatusBadge(wp, warmupData.plan.timezone_offset_minutes);
                          return (
                            <span
                              title={badge.title}
                              className={`rounded px-1.5 py-0.5 font-mono text-[10px] font-medium leading-none ${badge.cls}`}
                            >
                              {badge.label}
                            </span>
                          );
                        })()}
                      </div>
                    </div>

                    <div className="flex shrink-0 items-center gap-1">
                      {acc.is_active ? (
                        <span className="inline-flex h-7 items-center gap-1 rounded-md bg-emerald-50 px-2 text-xs font-medium text-emerald-700 dark:bg-emerald-500/15 dark:text-emerald-300">
                          <Check className="h-3.5 w-3.5" />
                          使用中
                        </span>
                      ) : (
                        <button
                          onClick={() => handleSwitch(acc)}
                          disabled={isSwitching}
                          className="btn-primary h-7 px-2.5 text-xs"
                        >
                          <ArrowRightLeft className="h-3 w-3" />
                          {isSwitching ? "切换中" : "切换"}
                        </button>
                      )}
                      <button
                        onClick={() => handleRefreshOne(acc)}
                        disabled={isRefreshing}
                        title="刷新实时额度"
                        className="btn-ghost h-7 w-7 p-0 text-zinc-500 dark:text-zinc-400"
                      >
                        <RefreshCw className={`h-3.5 w-3.5 ${isRefreshing ? "animate-spin" : ""}`} />
                      </button>
                    </div>
                  </div>

                  {q?.last_error && (
                    <div className="flex items-start gap-2 rounded-md border border-rose-500/25 bg-rose-50 px-3 py-2 text-xs text-rose-600 dark:bg-rose-500/10 dark:text-rose-300">
                      <AlertTriangle className="mt-0.5 h-3.5 w-3.5 shrink-0" />
                      <span className="break-all">
                        {q.http_status ? `HTTP ${q.http_status} · ` : ""}
                        {q.last_error}
                      </span>
                    </div>
                  )}

                  {q ? (
                    <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-2">
                      {poolColumns.map((col) => {
                        const group = findGroupByColumnKey(q.groups, col.key);
                        if (!group) return null;
                        return (
                          <div key={col.key} className="card-muted p-3">
                            <div className="mb-2 text-xs font-medium text-zinc-600 dark:text-zinc-300">
                              {col.label}
                            </div>
                            <PoolQuotaRows group={group} nowMs={nowMs} />
                          </div>
                        );
                      })}

                      {q.image_models.length > 0 && (
                        <div className="card-muted p-3 sm:col-span-2">
                          <div className="mb-2 text-xs font-medium text-zinc-600 dark:text-zinc-300">
                            图片生成（共享额度）
                          </div>
                          <ImageQuotaRows models={q.image_models} nowMs={nowMs} />
                        </div>
                      )}
                    </div>
                  ) : (
                    <div className="card-muted px-3 py-4 text-center text-xs text-zinc-500">
                      尚未拉取实时配额，点击右上角刷新按钮获取。
                    </div>
                  )}

                  {isExpanded && <ModelDetailGrid acc={acc} nowMs={nowMs} />}
                </div>

                <div className="mt-3.5 flex items-center justify-between border-t border-zinc-100 pt-2.5 text-xs dark:border-white/[0.06]">
                  <div className="flex items-center gap-2">
                    <button
                      onClick={() => onJumpToAccountStats(acc.email)}
                      className="inline-flex items-center gap-1 text-zinc-500 hover:text-zinc-900 dark:text-zinc-400 dark:hover:text-zinc-100"
                    >
                      <BarChart3 className="h-3.5 w-3.5" />
                      账单
                    </button>
                    {canExpand && (
                      <button
                        onClick={() => toggleExpanded(acc.id)}
                        className="inline-flex items-center gap-1 text-zinc-500 hover:text-zinc-900 dark:text-zinc-400 dark:hover:text-zinc-100"
                      >
                        {isExpanded ? (
                          <>
                            <ChevronUp className="h-3.5 w-3.5" />
                            收起明细
                          </>
                        ) : (
                          <>
                            <ChevronDown className="h-3.5 w-3.5" />
                            全部模型 ({q?.models.length ?? 0})
                          </>
                        )}
                      </button>
                    )}
                  </div>

                  {isConfirmDelete ? (
                    <div className="inline-flex items-center gap-1.5">
                      <button
                        onClick={() => handleDelete(acc)}
                        className="rounded bg-rose-600 px-2 py-0.5 text-xs font-medium text-white hover:bg-rose-700"
                      >
                        确认移除
                      </button>
                      <button
                        onClick={() => setConfirmDeleteId(null)}
                        className="text-zinc-500 hover:text-zinc-900 dark:text-zinc-400"
                      >
                        取消
                      </button>
                    </div>
                  ) : (
                    <button
                      onClick={() => setConfirmDeleteId(acc.id)}
                      className="inline-flex items-center gap-1 text-zinc-400 hover:text-rose-600 dark:hover:text-rose-400"
                    >
                      <Trash2 className="h-3.5 w-3.5" />
                      移除
                    </button>
                  )}
                </div>
              </div>
            );
          })}
        </div>
      )}

      <QuotaAnalyticsSection vault={vault} nowMs={nowMs} />

      {rowMenu && activeMenuAccount && (
        <div
          ref={rowMenuRef}
          role="menu"
          style={{
            position: "fixed",
            top: rowMenu.top,
            bottom: rowMenu.bottom,
            right: rowMenu.right,
          }}
          className="z-40 w-44 rounded-lg border border-zinc-200 bg-white p-1 shadow-lg dark:border-white/12 dark:bg-[#1a1d24]"
        >
          <button
            type="button"
            role="menuitem"
            onClick={() => {
              const email = activeMenuAccount.email;
              setRowMenu(null);
              setConfirmDeleteId(null);
              onJumpToAccountStats(email);
            }}
            className="flex w-full items-center gap-2 rounded-md px-2.5 py-2 text-left text-xs text-zinc-700 transition hover:bg-zinc-100 dark:text-zinc-200 dark:hover:bg-white/[0.07]"
          >
            <BarChart3 className="h-3.5 w-3.5 text-zinc-400" />
            查看用量账单
          </button>

          <div className="my-1 border-t border-zinc-100 dark:border-white/[0.06]" />

          {confirmDeleteId === activeMenuAccount.id ? (
            <div className="space-y-1.5 px-2 py-1.5">
              <div className="text-[11px] font-medium text-rose-600 dark:text-rose-400">
                确认移除此账号？
              </div>
              <div className="flex items-center gap-1.5">
                <button
                  type="button"
                  onClick={() => handleDelete(activeMenuAccount)}
                  className="h-7 flex-1 rounded-md bg-rose-600 px-2 text-xs font-medium text-white hover:bg-rose-700"
                >
                  确认移除
                </button>
                <button
                  type="button"
                  onClick={() => setConfirmDeleteId(null)}
                  className="btn-ghost h-7 px-2 text-xs"
                >
                  取消
                </button>
              </div>
            </div>
          ) : (
            <button
              type="button"
              role="menuitem"
              onClick={() => setConfirmDeleteId(activeMenuAccount.id)}
              className="flex w-full items-center gap-2 rounded-md px-2.5 py-2 text-left text-xs text-rose-600 transition hover:bg-rose-50 dark:text-rose-400 dark:hover:bg-rose-500/10"
            >
              <Trash2 className="h-3.5 w-3.5" />
              移除账号
            </button>
          )}
        </div>
      )}

      {modal === "import" && (
        <ImportAccountModal
          importing={importing}
          onClose={() => setModal(null)}
          onConfirm={handleImportCurrent}
        />
      )}

      {modal === "oauth" && (
        <OAuthAccountModal
          oauthConfigured={vault?.oauth_configured ?? false}
          oauthUrl={oauthUrl}
          oauthCallbackInput={oauthCallbackInput}
          startingOauth={startingOauth}
          submittingOauthCallback={submittingOauthCallback}
          copiedOauth={copiedOauth}
          onChangeCallback={setOauthCallbackInput}
          onCopyUrl={handleCopyOAuthUrl}
          onRestart={startOAuthSession}
          onSubmit={handleSubmitOAuthCallback}
          onSwitchToImport={() => setModal("import")}
          onClose={() => setModal(null)}
        />
      )}
    </div>
  );
}
