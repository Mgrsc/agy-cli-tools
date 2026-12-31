import { deltaPercent } from "../lib/period";

interface DeltaBadgeProps {
  current: number;
  previous: number | undefined;
  upIsBad?: boolean;
}

const EXTREME_PCT_THRESHOLD = 1000;
const MAX_DISPLAY_RATIO = 999;

function formatDeltaMagnitude(pct: number, current: number, previous: number): string {
  const absPct = Math.abs(pct);
  if (absPct >= EXTREME_PCT_THRESHOLD && previous > 0) {
    const ratio = current / previous;
    if (ratio > MAX_DISPLAY_RATIO) return `>${MAX_DISPLAY_RATIO}x`;
    return `${ratio.toFixed(ratio >= 100 ? 0 : 1)}x`;
  }
  return `${absPct.toFixed(1)}%`;
}

export function DeltaBadge({ current, previous, upIsBad = false }: DeltaBadgeProps) {
  if (previous === undefined) return null;
  const pct = deltaPercent(current, previous);
  if (pct === null) {
    return (
      <span className="text-xs text-zinc-400 dark:text-zinc-500" title="上一周期无数据，无法对比">
        较上期 —
      </span>
    );
  }
  const up = pct > 0;
  const flat = Math.abs(pct) < 0.5;
  const isBad = up ? upIsBad : !upIsBad;
  const tone = flat
    ? "text-zinc-500 dark:text-zinc-400"
    : isBad
      ? "text-rose-600 dark:text-rose-400"
      : "text-emerald-600 dark:text-emerald-400";
  const arrow = flat ? "→" : up ? "▲" : "▼";
  const magnitude = formatDeltaMagnitude(pct, current, previous);
  const exactSign = pct > 0 ? "+" : "";
  const title = `与紧邻的等长上一周期对比：${exactSign}${pct.toFixed(1)}%（上期 ${previous.toLocaleString()}）`;

  return (
    <span className={`inline-flex items-baseline gap-1 text-xs ${tone}`} title={title}>
      <span className="font-mono font-medium tabular-nums">
        {arrow} {magnitude}
      </span>
      <span className="text-[11px] opacity-80">较上期</span>
    </span>
  );
}
