import {
  ModelQuotaSnapshot,
  QuotaBucketSnapshot,
  QuotaGroupSnapshot,
  VaultAccount,
} from "../../api";

export interface PoolColumnDef {
  key: string;
  label: string;
}

export interface QuotaTone {
  text: string;
  bar: string;
  track: string;
  pill: string;
  exhausted: boolean;
}

const POOL_ORDER: Record<string, number> = {
  gemini: 0,
  "gemini-pro": 1,
  "gemini-flash": 2,
  claude: 3,
};

export function clampPct(pct: number): number {
  if (!Number.isFinite(pct)) return 0;
  return Math.max(0, Math.min(100, pct));
}

export function formatQuotaPct(pct: number): string {
  const clamped = clampPct(pct);
  if (clamped <= 0.05) return "0%";
  if (clamped < 1) return "<1%";
  return `${Math.round(clamped)}%`;
}

export function formatResetShort(resetTime?: string | null, nowMs = Date.now()): string {
  if (!resetTime || !resetTime.trim()) return "";
  const ms = Date.parse(resetTime);
  if (Number.isNaN(ms)) return "";
  const diffSec = Math.floor((ms - nowMs) / 1000);
  if (diffSec <= 0) return "即将";
  const days = Math.floor(diffSec / 86400);
  const hours = Math.floor((diffSec % 86400) / 3600);
  const mins = Math.floor((diffSec % 3600) / 60);
  if (days > 0) return `${days}d${hours}h`;
  if (hours > 0) return `${hours}h${mins}m`;
  return `${Math.max(1, mins)}m`;
}

export function quotaTone(pct: number): QuotaTone {
  const clamped = clampPct(pct);
  if (clamped <= 0.05) {
    return {
      text: "text-rose-600 dark:text-rose-400",
      bar: "bg-rose-500",
      track: "bg-rose-500/15 dark:bg-rose-500/20",
      pill: "bg-rose-50 text-rose-700 dark:bg-rose-500/15 dark:text-rose-300",
      exhausted: true,
    };
  }
  if (clamped <= 15) {
    return {
      text: "text-rose-600 dark:text-rose-400",
      bar: "bg-rose-500",
      track: "bg-gray-200/80 dark:bg-white/[0.08]",
      pill: "bg-rose-50 text-rose-700 dark:bg-rose-500/15 dark:text-rose-300",
      exhausted: false,
    };
  }
  if (clamped <= 40) {
    return {
      text: "text-amber-600 dark:text-amber-400",
      bar: "bg-amber-500",
      track: "bg-gray-200/80 dark:bg-white/[0.08]",
      pill: "bg-amber-50 text-amber-700 dark:bg-amber-500/15 dark:text-amber-300",
      exhausted: false,
    };
  }
  return {
    text: "text-emerald-600 dark:text-emerald-400",
    bar: "bg-emerald-500",
    track: "bg-gray-200/80 dark:bg-white/[0.08]",
    pill: "bg-emerald-50 text-emerald-700 dark:bg-emerald-500/15 dark:text-emerald-300",
    exhausted: false,
  };
}

export function tierBadgeClass(tier?: string): string {
  switch ((tier || "").toUpperCase()) {
    case "ULTRA":
      return "bg-zinc-900 text-white dark:bg-zinc-100 dark:text-zinc-900";
    case "PRO":
      return "bg-zinc-100 text-zinc-700 ring-1 ring-inset ring-zinc-300/70 dark:bg-white/[0.08] dark:text-zinc-200 dark:ring-white/10";
    case "ENTERPRISE":
      return "bg-emerald-50 text-emerald-700 dark:bg-emerald-500/15 dark:text-emerald-300";
    default:
      return "bg-zinc-100 text-zinc-500 dark:bg-white/[0.06] dark:text-zinc-400";
  }
}

export function sortBuckets(buckets: QuotaBucketSnapshot[]): QuotaBucketSnapshot[] {
  const rank = (w: string) => {
    const lower = w.toLowerCase();
    if (lower === "5h") return 0;
    if (lower === "7d") return 1;
    return 2;
  };
  return [...buckets].sort((a, b) => rank(a.window) - rank(b.window));
}

export function compactPoolLabel(displayName: string): string {
  const trimmed = displayName.trim();
  const lower = trimmed.toLowerCase();
  if (lower === "gemini models" || lower === "all models") return "Gemini";
  if (
    lower === "claude and gpt models" ||
    lower === "claude & gpt models" ||
    lower === "claude / 3p"
  ) {
    return "Claude / GPT";
  }
  if (lower === "gemini pro / g4") return "Gemini Pro";
  return trimmed;
}

export function compactImageModelName(displayName: string): string {
  const trimmed = displayName.trim();
  if (trimmed.startsWith("Gemini ")) {
    return trimmed.slice("Gemini ".length);
  }
  return trimmed;
}

export function poolKeyForGroup(group: QuotaGroupSnapshot): PoolColumnDef {
  const lower = group.display_name.trim().toLowerCase();
  if (lower.includes("claude") || lower.includes("gpt") || lower.includes("3p")) {
    return { key: "claude", label: "Claude / GPT" };
  }
  if (lower === "gemini flash") {
    return { key: "gemini-flash", label: "Gemini Flash" };
  }
  if (lower === "gemini pro / g4" || lower === "gemini pro") {
    return { key: "gemini-pro", label: "Gemini Pro" };
  }
  if (lower === "gemini models" || lower === "gemini" || lower === "all models") {
    return { key: "gemini", label: "Gemini" };
  }
  const label = compactPoolLabel(group.display_name);
  return { key: `other:${label.toLowerCase()}`, label };
}

export function collectPoolColumns(accounts: VaultAccount[]): PoolColumnDef[] {
  const map = new Map<string, PoolColumnDef>();
  for (const acc of accounts) {
    for (const g of acc.quota?.groups ?? []) {
      const def = poolKeyForGroup(g);
      if (!map.has(def.key)) {
        map.set(def.key, def);
      }
    }
  }
  if (map.size === 0) {
    return [
      { key: "gemini", label: "Gemini" },
      { key: "claude", label: "Claude / GPT" },
    ];
  }
  return [...map.values()].sort((a, b) => {
    const ra = POOL_ORDER[a.key] ?? 99;
    const rb = POOL_ORDER[b.key] ?? 99;
    if (ra !== rb) return ra - rb;
    return a.label.localeCompare(b.label);
  });
}

export function findGroupByColumnKey(
  groups: QuotaGroupSnapshot[],
  key: string
): QuotaGroupSnapshot | undefined {
  return groups.find((g) => poolKeyForGroup(g).key === key);
}

export function effectiveGroupPct(group?: QuotaGroupSnapshot): number | null {
  if (!group || group.buckets.length === 0) return null;
  let minPct = 100;
  for (const b of group.buckets) {
    const pct = clampPct(b.remaining_fraction * 100);
    if (pct < minPct) minPct = pct;
  }
  return minPct;
}

export function effectiveImagePct(models?: ModelQuotaSnapshot[]): number | null {
  if (!models || models.length === 0) return null;
  let sum = 0;
  for (const m of models) {
    sum += clampPct(m.remaining_fraction * 100);
  }
  return sum / models.length;
}

export function accountAvailabilityScore(acc: VaultAccount): number {
  const q = acc.quota;
  if (!q || q.last_error) return -1;
  const poolScores = q.groups
    .map((g) => effectiveGroupPct(g))
    .filter((v): v is number => v !== null);
  const imgScore = effectiveImagePct(q.image_models);
  if (poolScores.length === 0 && imgScore === null) return -1;
  const textAvg =
    poolScores.length > 0
      ? poolScores.reduce((sum, v) => sum + v, 0) / poolScores.length
      : imgScore ?? 0;
  const imgBonus = imgScore !== null ? imgScore * 0.15 : 0;
  const tierBonus =
    q.subscription_tier === "ULTRA" ? 8 : q.subscription_tier === "PRO" ? 4 : 0;
  return textAvg + imgBonus + tierBonus;
}

export function PoolQuotaRows({
  group,
  nowMs,
  compact = false,
}: {
  group: QuotaGroupSnapshot;
  nowMs: number;
  compact?: boolean;
}) {
  const buckets = sortBuckets(group.buckets);
  const minPct = effectiveGroupPct(group) ?? 100;
  const hasBottleneckContrast =
    buckets.length > 1 &&
    minPct <= 15 &&
    buckets.some((b) => clampPct(b.remaining_fraction * 100) > 40);

  return (
    <div className={compact ? "space-y-1.5" : "space-y-2"}>
      {buckets.map((bucket) => {
        const pct = clampPct(bucket.remaining_fraction * 100);
        const tone = quotaTone(pct);
        const reset = formatResetShort(bucket.reset_time, nowMs);
        const isIdleFull = !reset && pct >= 99.5;
        const dimmed = hasBottleneckContrast && pct > 40;
        const resetLabel = reset || (isIdleFull ? "满额" : "—");
        const resetTitle = reset
          ? `距离重置约 ${reset}（${bucket.reset_time}）`
          : isIdleFull
          ? "满额待命：尚未触发本轮重置倒计时"
          : "上游未返回重置时间";

        return (
          <div
            key={`${group.display_name}-${bucket.bucket_id}-${bucket.window}`}
            className={`grid items-center ${
              compact
                ? "grid-cols-[20px_minmax(34px,1fr)_34px_40px] gap-1.5"
                : "grid-cols-[22px_minmax(44px,1fr)_36px_42px] gap-2"
            } ${dimmed ? "opacity-55" : ""}`}
          >
            <span className="font-mono text-[11px] font-medium uppercase tracking-tight text-zinc-500 dark:text-zinc-400">
              {bucket.window}
            </span>
            <div className={`h-1.5 w-full overflow-hidden rounded-full ${tone.track}`}>
              <div
                className={`h-full rounded-full transition-all duration-300 ${tone.bar}`}
                style={{ width: `${pct}%` }}
              />
            </div>
            <span
              className={`text-right font-mono text-[13px] font-semibold leading-none tabular-nums ${tone.text}`}
            >
              {formatQuotaPct(pct)}
            </span>
            <span
              title={resetTitle}
              className={`truncate text-right font-mono text-[11px] leading-none tabular-nums ${
                isIdleFull
                  ? "text-emerald-600/80 dark:text-emerald-400/70"
                  : "text-zinc-500 dark:text-zinc-400"
              }`}
            >
              {resetLabel}
            </span>
          </div>
        );
      })}
    </div>
  );
}

export function ImageQuotaRows({
  models,
  nowMs,
  compact = false,
}: {
  models: ModelQuotaSnapshot[];
  nowMs: number;
  compact?: boolean;
}) {
  if (models.length === 0) return null;

  const pcts = models.map((m) => clampPct(m.remaining_fraction * 100));
  const minPct = Math.min(...pcts);
  const maxPct = Math.max(...pcts);
  const resets = models.map((m) => formatResetShort(m.reset_time, nowMs));
  const nonEmptyResets = resets.filter((r) => r !== "");
  const isShared =
    maxPct - minPct <= 0.5 &&
    (nonEmptyResets.length === 0 || nonEmptyResets.every((r) => r === nonEmptyResets[0]));

  const primaryReset = nonEmptyResets[0] ?? "";
  const tone = quotaTone(minPct);
  const isIdleFull = !primaryReset && minPct >= 99.5;
  const resetLabel = primaryReset || (isIdleFull ? "满额" : "—");
  const modelNames = models.map((m) => compactImageModelName(m.display_name)).join(" / ");
  const tooltip = isShared
    ? `共享图片额度（${modelNames}）${primaryReset ? ` · 重置 ${primaryReset}` : isIdleFull ? " · 满额待命" : ""}`
    : models
        .map((m, i) => `${compactImageModelName(m.display_name)}: ${formatQuotaPct(pcts[i])}${resets[i] ? ` (${resets[i]})` : ""}`)
        .join("\n");

  if (compact) {
    return (
      <div className="space-y-1.5" title={tooltip}>
        <div className="flex items-baseline justify-between gap-2">
          <span
            className={`font-mono text-[13px] font-semibold leading-none tabular-nums ${tone.text}`}
          >
            {formatQuotaPct(minPct)}
          </span>
          <span
            className={`truncate font-mono text-[11px] leading-none tabular-nums ${
              isIdleFull
                ? "text-emerald-600/80 dark:text-emerald-400/70"
                : "text-zinc-500 dark:text-zinc-400"
            }`}
          >
            {resetLabel}
          </span>
        </div>
        <div className={`h-1.5 w-full overflow-hidden rounded-full ${tone.track}`}>
          <div
            className={`h-full rounded-full transition-all duration-300 ${tone.bar}`}
            style={{ width: `${minPct}%` }}
          />
        </div>
        {!isShared && (
          <div className="truncate text-[10px] text-zinc-500 dark:text-zinc-400">
            {models.length} 模型独立计费
          </div>
        )}
      </div>
    );
  }

  return (
    <div className="space-y-1.5" title={tooltip}>
      <div className="grid grid-cols-[minmax(44px,1fr)_36px_42px] items-center gap-2">
        <div className={`h-1.5 w-full overflow-hidden rounded-full ${tone.track}`}>
          <div
            className={`h-full rounded-full transition-all duration-300 ${tone.bar}`}
            style={{ width: `${minPct}%` }}
          />
        </div>
        <span
          className={`text-right font-mono text-[13px] font-semibold leading-none tabular-nums ${tone.text}`}
        >
          {formatQuotaPct(minPct)}
        </span>
        <span
          className={`truncate text-right font-mono text-[11px] leading-none tabular-nums ${
            isIdleFull
              ? "text-emerald-600/80 dark:text-emerald-400/70"
              : "text-zinc-500 dark:text-zinc-400"
          }`}
        >
          {resetLabel}
        </span>
      </div>
      {!isShared && (
        <div className="text-[11px] text-zinc-500 dark:text-zinc-400">
          {models.length} 个模型独立计费（展开查看）
        </div>
      )}
    </div>
  );
}
