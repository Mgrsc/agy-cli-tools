import { useCallback, useEffect, useMemo, useState } from "react";
import {
  AlertTriangle,
  Clock,
  Flame,
  Globe,
  Loader2,
  RotateCcw,
  Save,
  Sparkles,
  Zap,
} from "lucide-react";
import {
  AccountWarmupPlan,
  AccountWarmupStatus,
  ProfileConfidence,
  WarmupConfig,
  WarmupConfigResponse,
  WarmupMode,
  api,
} from "../../api";
import { pushToast } from "../../lib/toast";

const DEFAULT_WARMUP_CONFIG: WarmupConfig = {
  version: 1,
  mode: "adaptive",
  lookback_days: 30,
  day_boundary_hour: 5,
  default_work_start_min: 9 * 60,
  default_work_end_min: 23 * 60,
  lead_minutes: 180,
  adaptive_use_measured_burn: true,
  split_weekday_weekend: true,
  stagger_accounts: true,
  stagger_step_minutes: null,
  idle_pause_days: 3,
  timezone_offset_minutes: null,
};

export function fmtWallMin(min: number): string {
  const norm = ((min % 1440) + 1440) % 1440;
  const h = Math.floor(norm / 60);
  const m = norm % 60;
  return `${String(h).padStart(2, "0")}:${String(m).padStart(2, "0")}`;
}

export function parseWallMin(raw: string, fallback: number): number {
  const parts = raw.split(":");
  if (parts.length !== 2) return fallback;
  const h = Number(parts[0]);
  const m = Number(parts[1]);
  if (!Number.isFinite(h) || !Number.isFinite(m) || h < 0 || h > 23 || m < 0 || m > 59) {
    return fallback;
  }
  return Math.floor(h) * 60 + Math.floor(m);
}

export function fmtTzOffset(mins: number): string {
  const sign = mins >= 0 ? "+" : "-";
  const abs = Math.abs(mins);
  const h = Math.floor(abs / 60);
  const m = abs % 60;
  return `UTC${sign}${String(h).padStart(2, "0")}:${String(m).padStart(2, "0")}`;
}

export function fmtTsWithOffset(ts: number | null, offsetMins: number, withDate = false): string {
  if (ts === null || !Number.isFinite(ts)) return "—";
  const shifted = new Date((ts + offsetMins * 60) * 1000);
  const mm = String(shifted.getUTCMonth() + 1).padStart(2, "0");
  const dd = String(shifted.getUTCDate()).padStart(2, "0");
  const hh = String(shifted.getUTCHours()).padStart(2, "0");
  const mi = String(shifted.getUTCMinutes()).padStart(2, "0");
  return withDate ? `${mm}-${dd} ${hh}:${mi}` : `${hh}:${mi}`;
}

export function warmupModeLabel(mode: WarmupMode): string {
  if (mode === "adaptive") return "智能自适应";
  if (mode === "scheduled") return "定时作息";
  return "24/7 立即";
}

export function warmupStatusBadge(
  plan: AccountWarmupPlan,
  tzOffsetMinutes: number
): { label: string; cls: string; title: string } {
  const nextShort = fmtTsWithOffset(plan.next_warmup_ts, tzOffsetMinutes, false);
  const holdShort = fmtTsWithOffset(plan.hold_until_ts, tzOffsetMinutes, false);
  const map: Record<AccountWarmupStatus, { label: string; cls: string }> = {
    holding: {
      label: `锁窗至 ${holdShort}`,
      cls: "bg-indigo-50 text-indigo-700 dark:bg-indigo-500/15 dark:text-indigo-300",
    },
    ready: {
      label: "可触发预热",
      cls: "bg-emerald-50 text-emerald-700 dark:bg-emerald-500/15 dark:text-emerald-300",
    },
    already_running: {
      label: plan.next_warmup_ts ? `下次 ${nextShort}` : "计时中",
      cls: "bg-zinc-100 text-zinc-600 dark:bg-white/[0.07] dark:text-zinc-300",
    },
    idle_paused: {
      label: "闲置休眠",
      cls: "bg-amber-50 text-amber-700 dark:bg-amber-500/15 dark:text-amber-300",
    },
    weekly_exhausted: {
      label: "周额耗尽",
      cls: "bg-rose-50 text-rose-700 dark:bg-rose-500/15 dark:text-rose-300",
    },
    error: {
      label: "配额异常",
      cls: "bg-rose-50 text-rose-700 dark:bg-rose-500/15 dark:text-rose-300",
    },
    disabled: {
      label: "未开启",
      cls: "bg-zinc-100 text-zinc-400 dark:bg-white/[0.04] dark:text-zinc-500",
    },
  };
  const item = map[plan.status];
  return { ...item, title: plan.reason };
}

function confidenceLabel(c: ProfileConfidence): string {
  if (c === "high") return "高置信";
  if (c === "medium") return "中置信";
  if (c === "low") return "低置信";
  return "回退默认";
}

interface WarmupSchedulePanelProps {
  externalData?: WarmupConfigResponse | null;
  onUpdated?: (res: WarmupConfigResponse) => void;
}

const MODES: Array<{
  id: WarmupMode;
  title: string;
  desc: string;
  icon: typeof Sparkles;
}> = [
  {
    id: "adaptive",
    title: "智能自适应",
    desc: "从历史记录学习作息与 5h 燃烧耗时，锁窗对齐最优相位",
    icon: Sparkles,
  },
  {
    id: "scheduled",
    title: "定时作息",
    desc: "按手动设置的开工/收工时间与提前量固定锁窗发车",
    icon: Clock,
  },
  {
    id: "immediate",
    title: "24/7 立即",
    desc: "满额且未计时时随时立即点亮（经典模式，不锁窗）",
    icon: Zap,
  },
];

export function WarmupSchedulePanel({ externalData, onUpdated }: WarmupSchedulePanelProps) {
  const [data, setData] = useState<WarmupConfigResponse | null>(externalData ?? null);
  const [draft, setDraft] = useState<WarmupConfig | null>(externalData?.config ?? null);
  const [loading, setLoading] = useState(!externalData);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const res = await api.vaultWarmupConfig();
      setData(res);
      setDraft(res.config);
      onUpdated?.(res);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setLoading(false);
    }
  }, [onUpdated]);

  useEffect(() => {
    if (externalData) {
      setData(externalData);
      setDraft((prev) => {
        if (!prev || !data) return externalData.config;
        const wasDirty = JSON.stringify(prev) !== JSON.stringify(data.config);
        return wasDirty ? prev : externalData.config;
      });
      setLoading(false);
    } else {
      void load();
    }
  }, [externalData]);

  const isDirty = useMemo(() => {
    if (!data || !draft) return false;
    return JSON.stringify(data.config) !== JSON.stringify(draft);
  }, [data, draft]);

  const browserTzOffset = useMemo(() => -new Date().getTimezoneOffset(), []);
  const serverTzOffset = data?.plan.timezone_offset_minutes ?? browserTzOffset;
  const tzMismatch = data !== null && serverTzOffset !== browserTzOffset;

  const handleSave = async () => {
    if (!draft || saving) return;
    setSaving(true);
    setError(null);
    try {
      const res = await api.saveVaultWarmupConfig(draft);
      setData(res);
      setDraft(res.config);
      onUpdated?.(res);
      pushToast("ok", "预热策略已保存");
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e);
      setError(msg);
      pushToast("error", `保存失败：${msg}`);
    } finally {
      setSaving(false);
    }
  };

  if (loading && !draft) {
    return (
      <div className="card flex items-center gap-2 p-4 text-xs text-zinc-500">
        <Loader2 className="h-4 w-4 animate-spin" />
        加载预热策略与作息画像…
      </div>
    );
  }

  if (!draft || !data) {
    return (
      <div className="card flex items-center justify-between gap-3 p-4 text-xs text-rose-600 dark:text-rose-300">
        <span>加载预热策略失败：{error || "未知错误"}</span>
        <button onClick={() => void load()} className="btn-ghost h-7 px-2.5 text-xs">
          重试
        </button>
      </div>
    );
  }

  const { plan } = data;
  const { profile } = plan;
  const maxHourly = Math.max(1, ...profile.hourly_requests);

  const warmupHours = new Map<number, number[]>();
  for (const acc of plan.accounts) {
    if (acc.auto_warmup && acc.next_warmup_ts !== null) {
      const shifted = new Date((acc.next_warmup_ts + plan.timezone_offset_minutes * 60) * 1000);
      const h = shifted.getUTCHours();
      const list = warmupHours.get(h) ?? [];
      list.push(acc.slot ?? 0);
      warmupHours.set(h, list);
    }
  }

  return (
    <div className="card space-y-4 p-4">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <Flame className="h-4 w-4 text-amber-500" />
          <h3 className="text-sm font-semibold text-zinc-900 dark:text-zinc-100">
            自动预热策略与作息排期
          </h3>
          <span className="rounded bg-zinc-100 px-1.5 py-0.5 font-mono text-[11px] text-zinc-600 dark:bg-white/[0.07] dark:text-zinc-300">
            {fmtTzOffset(plan.timezone_offset_minutes)}
          </span>
          {plan.global_state === "idle_paused" && (
            <span className="rounded bg-amber-50 px-1.5 py-0.5 text-[11px] font-medium text-amber-700 dark:bg-amber-500/15 dark:text-amber-300">
              连续闲置休眠中
            </span>
          )}
        </div>
        <div className="flex items-center gap-1.5">
          <button
            type="button"
            onClick={() => setDraft({ ...DEFAULT_WARMUP_CONFIG })}
            className="btn-ghost h-7 px-2 text-xs"
            title="恢复默认策略参数"
          >
            <RotateCcw className="h-3.5 w-3.5" />
            恢复默认
          </button>
          {isDirty && (
            <button
              type="button"
              onClick={() => setDraft(data.config)}
              className="btn-ghost h-7 px-2 text-xs"
            >
              放弃
            </button>
          )}
          <button
            type="button"
            disabled={!isDirty || saving}
            onClick={() => void handleSave()}
            className="btn-primary h-7 px-2.5 text-xs"
          >
            {saving ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Save className="h-3.5 w-3.5" />}
            {saving ? "保存中…" : "保存策略"}
          </button>
        </div>
      </div>

      {error && (
        <div className="flex items-center gap-2 rounded-md border border-rose-500/30 bg-rose-50 px-3 py-2 text-xs text-rose-600 dark:bg-rose-500/10 dark:text-rose-300">
          <AlertTriangle className="h-3.5 w-3.5 shrink-0" />
          <span>{error}</span>
        </div>
      )}

      {tzMismatch && (
        <div className="flex flex-wrap items-center justify-between gap-2 rounded-md border border-amber-500/30 bg-amber-50 px-3 py-2 text-xs text-amber-800 dark:bg-amber-500/10 dark:text-amber-200">
          <span className="flex items-center gap-1.5">
            <Globe className="h-3.5 w-3.5 shrink-0" />
            服务端当前按 <strong>{fmtTzOffset(serverTzOffset)}</strong> 计算作息，与浏览器时区{" "}
            <strong>{fmtTzOffset(browserTzOffset)}</strong> 不一致。
          </span>
          <button
            type="button"
            onClick={() => setDraft({ ...draft, timezone_offset_minutes: browserTzOffset })}
            className="rounded bg-amber-600 px-2 py-1 text-[11px] font-medium text-white hover:bg-amber-700"
          >
            一键对齐浏览器时区
          </button>
        </div>
      )}

      <div className="grid grid-cols-1 gap-2 sm:grid-cols-3">
        {MODES.map((m) => {
          const Icon = m.icon;
          const active = draft.mode === m.id;
          return (
            <button
              key={m.id}
              type="button"
              onClick={() => setDraft({ ...draft, mode: m.id })}
              className={`rounded-lg border p-3 text-left transition ${
                active
                  ? "border-indigo-500 bg-indigo-50/70 dark:border-indigo-400 dark:bg-indigo-500/10"
                  : "border-zinc-200 bg-white hover:border-zinc-300 dark:border-white/10 dark:bg-white/[0.02] dark:hover:border-white/20"
              }`}
            >
              <div className="flex items-center gap-1.5 text-xs font-semibold text-zinc-900 dark:text-zinc-100">
                <Icon className={`h-3.5 w-3.5 ${active ? "text-indigo-500" : "text-zinc-400"}`} />
                {m.title}
              </div>
              <p className="mt-1 text-[11px] leading-relaxed text-zinc-500 dark:text-zinc-400">
                {m.desc}
              </p>
            </button>
          );
        })}
      </div>

      {draft.mode !== "immediate" && (
        <div className="grid grid-cols-1 gap-3 rounded-lg border border-zinc-200/80 bg-zinc-50/60 p-3 dark:border-white/[0.08] dark:bg-white/[0.02] md:grid-cols-2 lg:grid-cols-3">
          {draft.mode === "scheduled" && (
            <>
              <label className="space-y-1 text-xs">
                <span className="text-zinc-500 dark:text-zinc-400">目标开工时间</span>
                <input
                  type="time"
                  value={fmtWallMin(draft.default_work_start_min)}
                  onChange={(e) =>
                    setDraft({
                      ...draft,
                      default_work_start_min: parseWallMin(
                        e.target.value,
                        draft.default_work_start_min
                      ),
                    })
                  }
                  className="input h-8 w-full font-mono text-xs"
                />
              </label>
              <label className="space-y-1 text-xs">
                <span className="text-zinc-500 dark:text-zinc-400">收工时间（进入锁窗）</span>
                <input
                  type="time"
                  value={fmtWallMin(draft.default_work_end_min)}
                  onChange={(e) =>
                    setDraft({
                      ...draft,
                      default_work_end_min: parseWallMin(
                        e.target.value,
                        draft.default_work_end_min
                      ),
                    })
                  }
                  className="input h-8 w-full font-mono text-xs"
                />
              </label>
            </>
          )}

          {(draft.mode === "scheduled" || !draft.adaptive_use_measured_burn) && (
            <label className="space-y-1 text-xs">
              <span className="text-zinc-500 dark:text-zinc-400">提前预热时长（分钟，30–270）</span>
              <input
                type="number"
                min={30}
                max={270}
                step={10}
                value={draft.lead_minutes}
                onChange={(e) =>
                  setDraft({
                    ...draft,
                    lead_minutes: Math.max(30, Math.min(270, Number(e.target.value) || 180)),
                  })
                }
                className="input h-8 w-full font-mono text-xs"
              />
            </label>
          )}

          {draft.mode === "adaptive" && (
            <>
              <label className="space-y-1 text-xs">
                <span className="text-zinc-500 dark:text-zinc-400">回溯学习天数（7–90）</span>
                <input
                  type="number"
                  min={7}
                  max={90}
                  value={draft.lookback_days}
                  onChange={(e) =>
                    setDraft({
                      ...draft,
                      lookback_days: Math.max(7, Math.min(90, Number(e.target.value) || 30)),
                    })
                  }
                  className="input h-8 w-full font-mono text-xs"
                />
              </label>
              <label className="space-y-1 text-xs">
                <span className="text-zinc-500 dark:text-zinc-400">连续闲置休眠天数（0 禁用）</span>
                <input
                  type="number"
                  min={0}
                  max={30}
                  value={draft.idle_pause_days}
                  onChange={(e) =>
                    setDraft({
                      ...draft,
                      idle_pause_days: Math.max(0, Math.min(30, Number(e.target.value) || 0)),
                    })
                  }
                  className="input h-8 w-full font-mono text-xs"
                />
              </label>
              <label className="space-y-1 text-xs">
                <span className="text-zinc-500 dark:text-zinc-400">逻辑日切分点（0–8 点）</span>
                <input
                  type="number"
                  min={0}
                  max={8}
                  value={draft.day_boundary_hour}
                  onChange={(e) =>
                    setDraft({
                      ...draft,
                      day_boundary_hour: Math.max(0, Math.min(8, Number(e.target.value) || 0)),
                    })
                  }
                  className="input h-8 w-full font-mono text-xs"
                />
              </label>
            </>
          )}

          <label className="space-y-1 text-xs">
            <span className="text-zinc-500 dark:text-zinc-400">多账号错峰步长（留空自动均分）</span>
            <div className="flex items-center gap-2">
              <input
                type="checkbox"
                checked={draft.stagger_accounts}
                onChange={(e) => setDraft({ ...draft, stagger_accounts: e.target.checked })}
                className="h-4 w-4 rounded border-zinc-300"
              />
              <input
                type="number"
                min={15}
                max={180}
                disabled={!draft.stagger_accounts}
                placeholder="自动"
                value={draft.stagger_step_minutes ?? ""}
                onChange={(e) =>
                  setDraft({
                    ...draft,
                    stagger_step_minutes:
                      e.target.value.trim() === ""
                        ? null
                        : Math.max(15, Math.min(180, Number(e.target.value) || 60)),
                  })
                }
                className="input h-8 w-full font-mono text-xs disabled:opacity-50"
              />
            </div>
          </label>

          <label className="space-y-1 text-xs">
            <span className="text-zinc-500 dark:text-zinc-400">时区覆盖（留空跟随服务端）</span>
            <div className="flex items-center gap-1.5">
              <input
                type="number"
                min={-720}
                max={840}
                step={30}
                placeholder={`默认 (${fmtTzOffset(serverTzOffset)})`}
                value={draft.timezone_offset_minutes ?? ""}
                onChange={(e) =>
                  setDraft({
                    ...draft,
                    timezone_offset_minutes:
                      e.target.value.trim() === "" ? null : Number(e.target.value),
                  })
                }
                className="input h-8 w-full font-mono text-xs"
              />
              {draft.timezone_offset_minutes !== null && (
                <button
                  type="button"
                  onClick={() => setDraft({ ...draft, timezone_offset_minutes: null })}
                  className="btn-ghost h-8 shrink-0 px-2 text-[11px]"
                >
                  自动
                </button>
              )}
            </div>
          </label>

          {draft.mode === "adaptive" && (
            <div className="flex flex-wrap items-center gap-4 pt-1 text-xs md:col-span-2 lg:col-span-3">
              <label className="inline-flex items-center gap-1.5 text-zinc-700 dark:text-zinc-300">
                <input
                  type="checkbox"
                  checked={draft.adaptive_use_measured_burn}
                  onChange={(e) =>
                    setDraft({ ...draft, adaptive_use_measured_burn: e.target.checked })
                  }
                  className="h-3.5 w-3.5 rounded border-zinc-300"
                />
                根据实测 5h 燃烧耗时自动推算提前量
              </label>
              <label className="inline-flex items-center gap-1.5 text-zinc-700 dark:text-zinc-300">
                <input
                  type="checkbox"
                  checked={draft.split_weekday_weekend}
                  onChange={(e) =>
                    setDraft({ ...draft, split_weekday_weekend: e.target.checked })
                  }
                  className="h-3.5 w-3.5 rounded border-zinc-300"
                />
                区分工作日与周末作息
              </label>
            </div>
          )}
        </div>
      )}

      <div className="grid grid-cols-2 gap-2 text-xs sm:grid-cols-4">
        <div className="rounded-lg border border-zinc-200/80 px-3 py-2 dark:border-white/[0.08]">
          <div className="text-[11px] text-zinc-500 dark:text-zinc-400">工作日推断</div>
          <div className="mt-0.5 font-mono font-semibold text-zinc-900 dark:text-zinc-100">
            {profile.weekday
              ? `${fmtWallMin(profile.weekday.work_start_min)} – ${fmtWallMin(profile.weekday.work_end_min)}`
              : "回退默认"}
          </div>
          <div className="text-[10px] text-zinc-400">
            {profile.weekday ? `${profile.weekday.sample_days} 天 · ` : ""}
            {confidenceLabel(profile.weekday_confidence)}
          </div>
        </div>
        <div className="rounded-lg border border-zinc-200/80 px-3 py-2 dark:border-white/[0.08]">
          <div className="text-[11px] text-zinc-500 dark:text-zinc-400">周末推断</div>
          <div className="mt-0.5 font-mono font-semibold text-zinc-900 dark:text-zinc-100">
            {profile.weekend
              ? `${fmtWallMin(profile.weekend.work_start_min)} – ${fmtWallMin(profile.weekend.work_end_min)}`
              : "回退默认"}
          </div>
          <div className="text-[10px] text-zinc-400">
            {profile.weekend ? `${profile.weekend.sample_days} 天 · ` : ""}
            {confidenceLabel(profile.weekend_confidence)}
          </div>
        </div>
        <div className="rounded-lg border border-zinc-200/80 px-3 py-2 dark:border-white/[0.08]">
          <div className="text-[11px] text-zinc-500 dark:text-zinc-400">实测 5h 燃烧 / 提前量</div>
          <div className="mt-0.5 font-mono font-semibold text-zinc-900 dark:text-zinc-100">
            {profile.clamped_burn_minutes !== null
              ? `${profile.clamped_burn_minutes}m`
              : "默认"}{" "}
            / {plan.mode === "adaptive" ? profile.effective_lead_minutes : draft.lead_minutes}m
          </div>
          <div className="text-[10px] text-zinc-400">
            {profile.measured_burn_minutes !== null
              ? `原始 ${profile.measured_burn_minutes}m · ${profile.burn_episodes} 次耗尽`
              : `${profile.burn_episodes} 次耗尽样本`}
          </div>
        </div>
        <div className="rounded-lg border border-zinc-200/80 px-3 py-2 dark:border-white/[0.08]">
          <div className="text-[11px] text-zinc-500 dark:text-zinc-400">近 {profile.lookback_days} 天活跃</div>
          <div className="mt-0.5 font-mono font-semibold text-zinc-900 dark:text-zinc-100">
            {profile.total_active_days} 天
          </div>
          <div className="text-[10px] text-zinc-400">
            {profile.idle_days !== null
              ? `距上次活跃 ${profile.idle_days.toFixed(1)} 天`
              : "暂无本地请求记录"}
          </div>
        </div>
      </div>

      <div className="space-y-1.5">
        <div className="flex items-center justify-between text-[11px] text-zinc-500 dark:text-zinc-400">
          <span>24 小时活跃分布（近 {profile.lookback_days} 天）</span>
          <span className="flex items-center gap-2">
            <span className="inline-flex items-center gap-1">
              <span className="h-2 w-2 rounded-full bg-amber-500" />
              计划预热发射点
            </span>
          </span>
        </div>
        <div className="flex h-16 items-end gap-1 rounded-lg border border-zinc-200/70 bg-zinc-50/70 px-2 pb-1.5 pt-2 dark:border-white/[0.07] dark:bg-white/[0.02]">
          {profile.hourly_requests.map((count, hour) => {
            const pct = Math.max(4, Math.round((count / maxHourly) * 100));
            const slots = warmupHours.get(hour);
            return (
              <div
                key={hour}
                className="relative flex h-full flex-1 flex-col items-center justify-end"
                title={`${String(hour).padStart(2, "0")}:00 — ${count} 次请求${
                  slots ? ` · 预热槽位 ${slots.map((s) => `#${s}`).join(", ")}` : ""
                }`}
              >
                {slots && (
                  <span className="mb-0.5 h-1.5 w-1.5 rounded-full bg-amber-500" />
                )}
                <div
                  className={`w-full rounded-t-xs transition-all ${
                    slots
                      ? "bg-amber-400/80 dark:bg-amber-400/70"
                      : count > 0
                        ? "bg-indigo-500/65 dark:bg-indigo-400/60"
                        : "bg-zinc-200/70 dark:bg-white/[0.06]"
                  }`}
                  style={{ height: `${pct}%` }}
                />
              </div>
            );
          })}
        </div>
        <div className="flex justify-between px-1 font-mono text-[10px] text-zinc-400">
          <span>00:00</span>
          <span>06:00</span>
          <span>12:00</span>
          <span>18:00</span>
          <span>23:00</span>
        </div>
      </div>

      {plan.accounts.length > 0 && (
        <div className="overflow-x-auto rounded-lg border border-zinc-200/80 dark:border-white/[0.08]">
          <table className="w-full border-collapse text-left text-xs">
            <thead>
              <tr className="border-b border-zinc-200/80 bg-zinc-50/80 text-[11px] text-zinc-500 dark:border-white/[0.08] dark:bg-white/[0.02] dark:text-zinc-400">
                <th className="px-2.5 py-1.5">账号</th>
                <th className="px-2 py-1.5">槽位</th>
                <th className="px-2 py-1.5">错峰</th>
                <th className="px-2 py-1.5">状态</th>
                <th className="px-2 py-1.5">下次预热</th>
                <th className="px-2 py-1.5">预计重置</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-zinc-100 dark:divide-white/[0.06]">
              {plan.accounts.map((acc) => {
                const badge = warmupStatusBadge(acc, plan.timezone_offset_minutes);
                return (
                  <tr key={acc.account_id} className="align-middle">
                    <td className="px-2.5 py-1.5 font-mono text-[11px]">
                      <span className="font-medium text-zinc-900 dark:text-zinc-100">
                        {acc.alias || acc.email}
                      </span>
                      {acc.is_active && (
                        <span className="ml-1.5 rounded bg-emerald-50 px-1 py-0.5 text-[10px] text-emerald-700 dark:bg-emerald-500/15 dark:text-emerald-300">
                          主号
                        </span>
                      )}
                    </td>
                    <td className="px-2 py-1.5 font-mono text-[11px] text-zinc-500">
                      {acc.slot !== null ? `#${acc.slot}` : "—"}
                    </td>
                    <td className="px-2 py-1.5 font-mono text-[11px] text-zinc-500">
                      +{acc.stagger_offset_minutes}m
                    </td>
                    <td className="px-2 py-1.5">
                      <span
                        title={badge.title}
                        className={`inline-block rounded px-1.5 py-0.5 text-[10px] font-medium ${badge.cls}`}
                      >
                        {badge.label}
                      </span>
                    </td>
                    <td className="px-2 py-1.5 font-mono text-[11px] text-zinc-700 dark:text-zinc-300">
                      {fmtTsWithOffset(acc.next_warmup_ts, plan.timezone_offset_minutes, true)}
                    </td>
                    <td className="px-2 py-1.5 font-mono text-[11px] text-zinc-700 dark:text-zinc-300">
                      {fmtTsWithOffset(acc.expected_reset_ts, plan.timezone_offset_minutes, true)}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}
    </div>
  );
}
