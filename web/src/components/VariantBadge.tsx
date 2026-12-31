interface VariantBadgeProps {
  variant: string;
  modelVersion?: string;
  count?: number;
  sharePct?: number;
}

function resolveVariantStyle(variant: string): string {
  const lower = variant.toLowerCase();
  if (lower === "control" || lower.startsWith("control-")) {
    return "bg-cyan-50 text-cyan-700 ring-1 ring-inset ring-cyan-500/25 dark:bg-cyan-500/12 dark:text-cyan-300 dark:ring-cyan-400/25";
  }
  if (lower === "tiered" || lower.startsWith("tiered-")) {
    return "bg-violet-50 text-violet-700 ring-1 ring-inset ring-violet-500/25 dark:bg-violet-500/12 dark:text-violet-300 dark:ring-violet-400/25";
  }
  if (
    lower.startsWith("gemini-") ||
    lower.startsWith("claude-") ||
    lower.startsWith("gpt-")
  ) {
    return "bg-orange-50 text-orange-700 ring-1 ring-inset ring-orange-500/25 dark:bg-orange-500/15 dark:text-orange-300 dark:ring-orange-400/30";
  }
  return "bg-amber-50 text-amber-700 ring-1 ring-inset ring-amber-500/25 dark:bg-amber-500/15 dark:text-amber-300 dark:ring-amber-400/30";
}

export function VariantBadge({
  variant,
  modelVersion,
  count,
  sharePct,
}: VariantBadgeProps) {
  if (!variant) return null;
  const cls = resolveVariantStyle(variant);
  const tooltip = modelVersion
    ? `后端实际返回 modelVersion: ${modelVersion}${count != null ? ` (${count} 次)` : ""}`
    : undefined;

  return (
    <span
      title={tooltip}
      className={`inline-flex items-center gap-1 rounded-md px-1.5 py-0.5 font-mono text-[10px] font-semibold leading-none tracking-tight ${cls}`}
    >
      <span>{variant}</span>
      {sharePct != null && (
        <span className="opacity-75 tabular-nums">{sharePct.toFixed(0)}%</span>
      )}
    </span>
  );
}
