import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Check,
  Code2,
  Copy,
  EyeOff,
  Gauge,
  GripVertical,
  LayoutTemplate,
  Palette,
  Plus,
  Power,
  RotateCcw,
  Save,
  Sliders,
  Sparkles,
  Undo2,
  X,
} from "lucide-react";
import {
  PreviewSpan,
  StatuslineConfig,
  StatuslineConfigResponse,
  StatuslinePreviewResponse,
  api,
} from "../api";
import { copyText } from "../lib/clipboard";
import { pushToast } from "../lib/toast";

type ScenarioId = "wide" | "standard" | "narrow" | "alert" | "live";
type ConfigTab = "layout" | "appearance" | "thresholds";
type LayoutZone = string;

const HIDDEN_ZONE = "hidden";
const MAX_LAYOUT_ROWS = 6;
const rowZone = (index: number): LayoutZone => `row-${index}`;
const zoneRowIndex = (zone: LayoutZone): number =>
  zone.startsWith("row-") ? Number(zone.slice(4)) : -1;

interface ThemeOption {
  id: string;
  label: string;
  desc: string;
  swatches: [string, string, string, string];
  terminalBg: string;
}

const THEME_OPTIONS: ThemeOption[] = [
  {
    id: "auto",
    label: "自动跟随 agy",
    desc: "读取 settings.json 配色",
    swatches: ["#bb9af7", "#7aa2f7", "#9ece6a", "#e0af68"],
    terminalBg: "#161922",
  },
  {
    id: "tokyo-night",
    label: "Tokyo Night",
    desc: "霓虹紫与冷蓝高对比",
    swatches: ["#bb9af7", "#7aa2f7", "#9ece6a", "#f7768e"],
    terminalBg: "#1a1b26",
  },
  {
    id: "catppuccin-macchiato",
    label: "Catppuccin",
    desc: "柔和粉彩低疲劳配色",
    swatches: ["#c6a0f6", "#8bd5ca", "#a6da95", "#ed8796"],
    terminalBg: "#24273a",
  },
  {
    id: "nord",
    label: "Nord",
    desc: "北欧极光冷色调",
    swatches: ["#b48ead", "#88c0d0", "#a3be8c", "#bf616a"],
    terminalBg: "#2e3440",
  },
  {
    id: "gruvbox-dark",
    label: "Gruvbox Dark",
    desc: "暖棕复古高辨识度",
    swatches: ["#d3869b", "#8ec07c", "#b8bb26", "#fb4934"],
    terminalBg: "#282828",
  },
];

const BAR_STYLES: Array<{ id: string; label: string; glyph: string }> = [
  { id: "parallelogram", label: "平行四边形", glyph: "▰▰▰▱▱" },
  { id: "line", label: "极简细线", glyph: "━━━──" },
  { id: "dot", label: "圆点矩阵", glyph: "●●●○○" },
  { id: "block", label: "经典方块", glyph: "███░░" },
];

const SCENARIOS: Array<{ id: ScenarioId; label: string; defaultWidth: number }> = [
  { id: "wide", label: "宽屏", defaultWidth: 140 },
  { id: "standard", label: "标准", defaultWidth: 108 },
  { id: "narrow", label: "窄屏", defaultWidth: 74 },
  { id: "alert", label: "告警", defaultWidth: 120 },
  { id: "live", label: "实时", defaultWidth: 120 },
];

interface ModuleToggleItem {
  key: keyof StatuslineConfig;
  title: string;
  desc: string;
}

const MODULE_TOGGLES: ModuleToggleItem[] = [
  {
    key: "show_cache_hit",
    title: "缓存命中率",
    desc: "在上下文进度旁显示当前回合的 Prompt Cache 命中率",
  },
  {
    key: "show_quota_reset",
    title: "配额重置倒计时",
    desc: "在 5h / 7d 额度旁展示距离下次恢复的剩余时间",
  },
  {
    key: "show_git_ahead_behind",
    title: "Git 领先与落后",
    desc: "在分支名后显示相对上游分支的 ↑ahead / ↓behind",
  },
  {
    key: "show_default_mode",
    title: "默认模式标签",
    desc: "在默认模式下也显式展示 default 徽章",
  },
  {
    key: "show_sandbox_when_off",
    title: "沙箱关闭提示",
    desc: "沙箱未开启时显示柔和的 sbx off 提示",
  },
];

const PATH_EXAMPLES = [
  "agy-cli-tools",
  "projects/agy-cli-tools",
  "dev/projects/agy-cli-tools",
  "user/dev/projects/agy-cli-tools",
  "home/user/dev/projects/agy-cli-tools",
  "/home/user/dev/projects/agy-cli-tools",
];

interface LayoutModuleMeta {
  id: string;
  label: string;
  hint: string;
  dot: string;
  defaultRow: number;
}

const LAYOUT_MODULES: LayoutModuleMeta[] = [
  { id: "state", label: "运行状态", hint: "READY / THINK / WORK", dot: "#10b981", defaultRow: 0 },
  { id: "model", label: "模型与推理", hint: "模型名与推理档位", dot: "#a855f7", defaultRow: 0 },
  { id: "mode", label: "执行模式", hint: "auto / plan 等模式标签", dot: "#06b6d4", defaultRow: 0 },
  { id: "path", label: "项目路径", hint: "工作目录名", dot: "#3b82f6", defaultRow: 0 },
  { id: "git", label: "Git 分支", hint: "分支、脏标记、领先落后", dot: "#6366f1", defaultRow: 0 },
  { id: "account", label: "账号徽章", hint: "@邮箱前缀（读取本地缓存）", dot: "#f59e0b", defaultRow: 0 },
  { id: "image_quota", label: "图片额度", hint: "图片共享额度 img xx%", dot: "#ec4899", defaultRow: 0 },
  { id: "server", label: "服务端口", hint: "dashboard 端口", dot: "#84cc16", defaultRow: 0 },
  { id: "status", label: "状态徽章", hint: "sbx / VIM / art / sub / task / queued", dot: "#fb923c", defaultRow: 0 },
  { id: "context", label: "上下文进度", hint: "进度条与缓存命中率", dot: "#14b8a6", defaultRow: 1 },
  { id: "quota", label: "配额窗口", hint: "5h / 7d 配额", dot: "#f43f5e", defaultRow: 1 },
  { id: "activity", label: "活动行", hint: "运行中的工具与子代理（建议单独一行）", dot: "#eab308", defaultRow: 2 },
];

const LAYOUT_MODULE_MAP: Record<string, LayoutModuleMeta> = Object.fromEntries(
  LAYOUT_MODULES.map((m) => [m.id, m])
);

type LabeledField = Exclude<keyof StatuslineConfig, "row1_modules" | "row2_modules">;

const FIELD_LABELS: Record<LabeledField, string> = {
  theme: "配色主题",
  bar_style: "进度条",
  show_activity_line: "活动状态行",
  show_cache_hit: "缓存命中率",
  show_quota_reset: "重置倒计时",
  show_git_ahead_behind: "Git 领先/落后",
  show_default_mode: "默认模式标签",
  show_sandbox_when_off: "沙箱关闭提示",
  compact_model_name: "紧凑模型名",
  show_model_variant: "模型变体标签",
  path_levels: "路径层级",
  context_warn_pct: "上下文告警",
  context_crit_pct: "上下文危险",
  quota_warn_pct: "配额告警",
  quota_crit_pct: "配额危险",
  tools_max_visible: "工具上限",
  agents_max_visible: "子代理上限",
  git_timeout_ms: "Git 超时",
  telemetry_enabled: "旁路遥测",
  show_account_badge: "账号徽章",
  show_image_quota: "图片额度",
  show_server_badge: "服务端口",
  rows: "行布局",
};

function formatFieldVal(key: keyof StatuslineConfig, val: unknown): string {
  if (typeof val === "boolean") return val ? "开" : "关";
  if (Array.isArray(val) && val.every((row) => Array.isArray(row))) {
    return (val as string[][])
      .map((row) => row.map((id) => LAYOUT_MODULE_MAP[id]?.label ?? id).join(" · "))
      .join(" / ");
  }
  if (Array.isArray(val)) {
    return val.map((id) => LAYOUT_MODULE_MAP[String(id)]?.label ?? String(id)).join(" · ") || "空";
  }
  if (key.endsWith("_pct")) return `${Math.round(Number(val))}%`;
  if (key === "git_timeout_ms") return `${val}ms`;
  return String(val);
}

function configsEqual(a: StatuslineConfig | null, b: StatuslineConfig | null): boolean {
  if (!a || !b) return true;
  return JSON.stringify(a) === JSON.stringify(b);
}

function terminalBgForTheme(resolvedTheme: string): string {
  const match = THEME_OPTIONS.find((t) => t.id === resolvedTheme);
  return match?.terminalBg ?? "#161922";
}

function ToggleSwitch({
  checked,
  onChange,
  disabled,
  ariaLabel,
}: {
  checked: boolean;
  onChange: (next: boolean) => void;
  disabled?: boolean;
  ariaLabel: string;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={ariaLabel}
      disabled={disabled}
      onClick={() => onChange(!checked)}
      className={`relative inline-flex h-5 w-9 shrink-0 items-center rounded-full transition-colors focus:outline-none focus:ring-2 focus:ring-zinc-400/40 disabled:cursor-not-allowed disabled:opacity-50 ${
        checked ? "bg-emerald-500" : "bg-gray-300 dark:bg-white/15"
      }`}
    >
      <span
        className={`inline-block h-3.5 w-3.5 transform rounded-full bg-white shadow-xs transition-transform ${
          checked ? "translate-x-[18px]" : "translate-x-[3px]"
        }`}
      />
    </button>
  );
}

export function StatuslineView() {
  const [serverData, setServerData] = useState<StatuslineConfigResponse | null>(null);
  const [draft, setDraft] = useState<StatuslineConfig | null>(null);
  const [agyEnabledDraft, setAgyEnabledDraft] = useState<boolean | null>(null);
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [resetting, setResetting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [toast, setToast] = useState<string | null>(null);

  const [activeTab, setActiveTab] = useState<ConfigTab>("layout");
  const [scenario, setScenario] = useState<ScenarioId>("wide");
  const [previewWidth, setPreviewWidth] = useState<number>(140);
  const [preview, setPreview] = useState<StatuslinePreviewResponse | null>(null);
  const [previewPulse, setPreviewPulse] = useState(false);

  const [showDiffPopover, setShowDiffPopover] = useState(false);
  const [showRawJson, setShowRawJson] = useState(false);
  const [selectedModuleId, setSelectedModuleId] = useState<string | null>("model");
  const [copiedJson, setCopiedJson] = useState(false);
  const [draggingId, setDraggingId] = useState<string | null>(null);
  const [dropTarget, setDropTarget] = useState<{ zone: LayoutZone; index: number } | null>(null);
  const previewReqId = useRef(0);

  const loadConfig = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const res = await api.statuslineConfig();
      setServerData(res);
      setDraft(res.config);
      setAgyEnabledDraft(res.agy_enabled);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    loadConfig();
  }, [loadConfig]);

  useEffect(() => {
    if (!draft) return;
    const reqId = ++previewReqId.current;
    const timer = window.setTimeout(async () => {
      try {
        const res = await api.previewStatusline(draft, scenario, previewWidth);
        if (reqId === previewReqId.current) {
          setPreview(res);
          setPreviewPulse(true);
          window.setTimeout(() => setPreviewPulse(false), 260);
        }
      } catch (e) {
        if (reqId === previewReqId.current) {
          setError(e instanceof Error ? e.message : String(e));
        }
      }
    }, 75);
    return () => window.clearTimeout(timer);
  }, [draft, scenario, previewWidth]);

  useEffect(() => {
    if (!toast) return;
    const t = window.setTimeout(() => setToast(null), 2800);
    return () => window.clearTimeout(t);
  }, [toast]);

  const changedItems = useMemo(() => {
    if (!serverData || !draft) return [];
    const list: Array<{ label: string; summary: string }> = [];
    (Object.keys(FIELD_LABELS) as LabeledField[]).forEach((key) => {
      if (JSON.stringify(serverData.config[key]) !== JSON.stringify(draft[key])) {
        list.push({
          label: FIELD_LABELS[key],
          summary: `${formatFieldVal(key, serverData.config[key])} → ${formatFieldVal(key, draft[key])}`,
        });
      }
    });
    if (serverData.agy_enabled !== agyEnabledDraft && agyEnabledDraft !== null) {
      list.push({
        label: "agy 总开关",
        summary: `${serverData.agy_enabled ? "开" : "关"} → ${agyEnabledDraft ? "开" : "关"}`,
      });
    }
    return list;
  }, [serverData, draft, agyEnabledDraft]);

  const isDirty = changedItems.length > 0;
  const isDefault = useMemo(() => {
    if (!serverData || !draft) return true;
    return configsEqual(serverData.defaults, draft);
  }, [serverData, draft]);

  useEffect(() => {
    if (!isDirty) setShowDiffPopover(false);
  }, [isDirty]);

  const handleSave = useCallback(async () => {
    if (!draft || saving) return;
    setSaving(true);
    setError(null);
    try {
      const nextAgyEnabled =
        serverData && serverData.agy_enabled !== agyEnabledDraft
          ? agyEnabledDraft
          : undefined;
      const res = await api.saveStatuslineConfig(draft, nextAgyEnabled);
      setServerData(res);
      setDraft(res.config);
      setAgyEnabledDraft(res.agy_enabled);
      setToast("已保存，终端下次刷新生效");
      pushToast("ok", "已保存，终端下次刷新生效");
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e);
      setError(msg);
      pushToast("error", `保存失败：${msg}`);
    } finally {
      setSaving(false);
    }
  }, [draft, saving, serverData, agyEnabledDraft]);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "s") {
        e.preventDefault();
        if (isDirty) handleSave();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [isDirty, handleSave]);

  const handleDiscard = () => {
    if (!serverData) return;
    setDraft(serverData.config);
    setAgyEnabledDraft(serverData.agy_enabled);
    setToast("已撤销未保存修改");
    pushToast("info", "已撤销未保存修改");
  };

  const handleReset = async () => {
    if (resetting) return;
    setResetting(true);
    setError(null);
    try {
      const res = await api.resetStatuslineConfig();
      setServerData(res);
      setDraft(res.config);
      setAgyEnabledDraft(res.agy_enabled);
      setToast("已恢复默认配置");
      pushToast("ok", "已恢复默认配置");
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e);
      setError(msg);
      pushToast("error", `恢复默认失败：${msg}`);
    } finally {
      setResetting(false);
    }
  };

  const handleSelectScenario = (next: ScenarioId) => {
    setScenario(next);
    const meta = SCENARIOS.find((s) => s.id === next);
    if (meta) setPreviewWidth(meta.defaultWidth);
  };

  const updateDraft = <K extends keyof StatuslineConfig>(
    key: K,
    value: StatuslineConfig[K]
  ) => {
    setDraft((prev) => {
      if (!prev) return prev;
      const next = { ...prev, [key]: value };
      if (key === "context_warn_pct" && typeof value === "number" && next.context_crit_pct < value) {
        next.context_crit_pct = value;
      }
      if (key === "context_crit_pct" && typeof value === "number" && next.context_warn_pct > value) {
        next.context_warn_pct = value;
      }
      if (key === "quota_warn_pct" && typeof value === "number" && next.quota_crit_pct > value) {
        next.quota_crit_pct = value;
      }
      if (key === "quota_crit_pct" && typeof value === "number" && next.quota_warn_pct < value) {
        next.quota_warn_pct = value;
      }
      return next;
    });
  };

  const withRows = (prev: StatuslineConfig, rows: string[][]): StatuslineConfig => {
    const placed = new Set(rows.flat());
    return {
      ...prev,
      rows,
      row1_modules: rows[0] ?? [],
      row2_modules: rows[1] ?? [],
      show_account_badge: placed.has("account"),
      show_image_quota: placed.has("image_quota"),
      show_server_badge: placed.has("server"),
      show_activity_line: placed.has("activity"),
    };
  };

  const moveLayoutModule = (
    moduleId: string,
    targetZone: LayoutZone,
    targetIndex?: number
  ) => {
    setDraft((prev) => {
      if (!prev) return prev;
      const targetRow = zoneRowIndex(targetZone);
      let adjustedIndex = targetIndex;
      if (targetRow >= 0 && adjustedIndex !== undefined) {
        const oldIdx = (prev.rows[targetRow] ?? []).indexOf(moduleId);
        if (oldIdx !== -1 && oldIdx < adjustedIndex) adjustedIndex -= 1;
      }
      const next = prev.rows.map((row) => row.filter((id) => id !== moduleId));
      if (targetRow >= 0 && targetRow < MAX_LAYOUT_ROWS) {
        while (next.length <= targetRow) next.push([]);
        const row = next[targetRow];
        const idx =
          adjustedIndex === undefined ? row.length : Math.max(0, Math.min(adjustedIndex, row.length));
        row.splice(idx, 0, moduleId);
      }
      return withRows(prev, next);
    });
  };

  const addLayoutRow = () =>
    setDraft((prev) =>
      prev && prev.rows.length < MAX_LAYOUT_ROWS ? withRows(prev, [...prev.rows, []]) : prev
    );

  const removeLayoutRow = (index: number) =>
    setDraft((prev) => (prev ? withRows(prev, prev.rows.filter((_, i) => i !== index)) : prev));

  const resetLayoutOrder = () => {
    if (!serverData) return;
    setDraft((prev) =>
      prev ? withRows(prev, serverData.defaults.rows.map((row) => [...row])) : prev
    );
  };

  const clearDragState = () => {
    setDraggingId(null);
    setDropTarget(null);
  };

  const handleCopyJson = async () => {
    if (!draft) return;
    if (await copyText(JSON.stringify(draft, null, 2))) {
      setCopiedJson(true);
      pushToast("ok", "已复制状态栏 JSON 配置");
      window.setTimeout(() => setCopiedJson(false), 1800);
    } else {
      setError("复制失败，请手动选中复制");
      pushToast("error", "复制失败，请手动选中复制");
    }
  };

  if (loading || !draft || !serverData) {
    return (
      <div className="space-y-4">
        <div className="card h-36 animate-pulse" />
        <div className="card h-80 animate-pulse" />
      </div>
    );
  }

  const resolvedTheme = preview?.resolved_theme ?? serverData.resolved_theme;
  const terminalBg = terminalBgForTheme(resolvedTheme);
  const placedIds = new Set(draft.rows.flat());
  const hiddenModules = LAYOUT_MODULES.filter((m) => !placedIds.has(m.id));
  const isDefaultLayout = JSON.stringify(draft.rows) === JSON.stringify(serverData.defaults.rows);

  const renderDraggableZone = (
    zone: LayoutZone,
    title: string,
    hint: string,
    items: string[],
    onRemove?: () => void
  ) => {
    const isZoneActive = dropTarget?.zone === zone;
    return (
      <div key={zone} className="flex flex-col gap-2 sm:flex-row sm:items-center">
        <div className="w-28 shrink-0">
          <div className="text-xs font-semibold text-gray-800 dark:text-gray-200">{title}</div>
          <div className="text-[11px] text-gray-400">{hint}</div>
          {onRemove && (
            <button
              type="button"
              onClick={onRemove}
              className="mt-0.5 text-[11px] text-gray-400 hover:text-red-500"
            >
              删除此行
            </button>
          )}
        </div>

        <div
          onDragOver={(e) => {
            e.preventDefault();
            e.dataTransfer.dropEffect = "move";
            if (!dropTarget || dropTarget.zone !== zone) {
              setDropTarget({ zone, index: items.length });
            }
          }}
          onDrop={(e) => {
            e.preventDefault();
            const id = e.dataTransfer.getData("text/plain") || draggingId;
            if (id && LAYOUT_MODULE_MAP[id]) {
              const idx =
                dropTarget && dropTarget.zone === zone ? dropTarget.index : items.length;
              moveLayoutModule(id, zone, idx);
            }
            clearDragState();
          }}
          className={`flex min-h-[46px] flex-1 flex-wrap items-center gap-1.5 rounded-xl px-2.5 py-2 transition-all ${
            isZoneActive
              ? "bg-blue-50/90 ring-2 ring-blue-500/50 dark:bg-blue-500/12"
              : "bg-gray-100/80 ring-1 ring-gray-200/80 dark:bg-white/[0.03] dark:ring-white/[0.07]"
          }`}
        >
          {items.length === 0 ? (
            <span className="px-1 text-xs text-gray-400">拖入模块到此行</span>
          ) : (
            items.map((id, idx) => {
              const meta = LAYOUT_MODULE_MAP[id];
              if (!meta) return null;
              const isDragging = draggingId === id;
              const showLeftBar =
                dropTarget?.zone === zone && dropTarget.index === idx && draggingId !== id;
              const showRightBar =
                dropTarget?.zone === zone &&
                dropTarget.index === idx + 1 &&
                idx === items.length - 1 &&
                draggingId !== id;

              return (
                <div key={id} className="relative flex items-center">
                  {showLeftBar && (
                    <span className="mr-1 h-6 w-0.5 rounded-full bg-blue-500" />
                  )}
                  <div
                    draggable
                    onDragStart={(e) => {
                      e.dataTransfer.setData("text/plain", id);
                      e.dataTransfer.effectAllowed = "move";
                      setDraggingId(id);
                    }}
                    onDragEnd={clearDragState}
                    onDragOver={(e) => {
                      e.preventDefault();
                      e.stopPropagation();
                      const rect = e.currentTarget.getBoundingClientRect();
                      const insertAfter = e.clientX > rect.left + rect.width / 2;
                      const nextIdx = insertAfter ? idx + 1 : idx;
                      if (
                        !dropTarget ||
                        dropTarget.zone !== zone ||
                        dropTarget.index !== nextIdx
                      ) {
                        setDropTarget({ zone, index: nextIdx });
                      }
                    }}
                    onDrop={(e) => {
                      e.preventDefault();
                      e.stopPropagation();
                      const dragged = e.dataTransfer.getData("text/plain") || draggingId;
                      if (dragged && LAYOUT_MODULE_MAP[dragged]) {
                        const rect = e.currentTarget.getBoundingClientRect();
                        const insertAfter = e.clientX > rect.left + rect.width / 2;
                        moveLayoutModule(dragged, zone, insertAfter ? idx + 1 : idx);
                      }
                      clearDragState();
                    }}
                    onClick={() => setSelectedModuleId(id)}
                    className={`group inline-flex cursor-grab select-none items-center gap-1.5 rounded-lg bg-white px-2.5 py-1.5 text-xs font-medium text-gray-800 shadow-2xs ring-1 transition active:cursor-grabbing dark:bg-[#1c1d22] dark:text-gray-100 ${
                      isDragging
                        ? "scale-95 opacity-40 ring-zinc-400"
                        : selectedModuleId === id
                        ? "ring-2 ring-zinc-900 dark:ring-zinc-200"
                        : "ring-gray-200/90 hover:ring-zinc-400 dark:ring-white/10 dark:hover:ring-white/30"
                    }`}
                  >
                    <GripVertical className="h-3.5 w-3.5 text-gray-300 transition group-hover:text-gray-500 dark:text-gray-600 dark:group-hover:text-gray-300" />
                    <span
                      className="h-2 w-2 shrink-0 rounded-full"
                      style={{ backgroundColor: meta.dot }}
                    />
                    <span>{meta.label}</span>
                    <button
                      type="button"
                      onClick={(e) => {
                        e.stopPropagation();
                        moveLayoutModule(id, HIDDEN_ZONE);
                      }}
                      title="隐藏此模块"
                      className="ml-0.5 rounded p-0.5 text-gray-400 opacity-0 transition hover:bg-gray-100 hover:text-gray-700 group-hover:opacity-100 dark:hover:bg-white/10 dark:hover:text-gray-200"
                    >
                      <X className="h-3 w-3" />
                    </button>
                  </div>
                  {showRightBar && (
                    <span className="ml-1 h-6 w-0.5 rounded-full bg-blue-500" />
                  )}
                </div>
              );
            })
          )}
        </div>
      </div>
    );
  };

  return (
    <div className="space-y-5">
      {error && (
        <div className="rounded-xl border border-red-200 bg-red-50 px-4 py-2.5 text-xs text-red-700 dark:border-red-500/30 dark:bg-red-500/10 dark:text-red-300">
          {error}
        </div>
      )}

      {toast && (
        <div className="flex items-center gap-2 rounded-xl border border-emerald-200 bg-emerald-50 px-4 py-2 text-xs font-medium text-emerald-700 dark:border-emerald-500/30 dark:bg-emerald-500/10 dark:text-emerald-300">
          <Check className="h-3.5 w-3.5 shrink-0" />
          <span>{toast}</span>
        </div>
      )}

      <section
        className={`sticky top-[72px] z-10 overflow-hidden rounded-xl border shadow-md transition-colors duration-150 ${
          previewPulse
            ? "border-zinc-500/80 dark:border-white/25"
            : "border-gray-800/80 dark:border-white/10"
        }`}
        style={{ backgroundColor: terminalBg }}
      >
        <div className="flex flex-wrap items-center justify-between gap-2 border-b border-white/[0.08] bg-black/20 px-4 py-2.5">
          <div className="flex flex-wrap items-center gap-3">
            <div className="flex items-center gap-1.5">
              <span className="h-2.5 w-2.5 rounded-full bg-[#ff5f56]/90" />
              <span className="h-2.5 w-2.5 rounded-full bg-[#ffbd2e]/90" />
              <span className="h-2.5 w-2.5 rounded-full bg-[#27c93f]/90" />
            </div>

            <div className="flex items-center rounded-lg bg-white/[0.06] p-0.5">
              {SCENARIOS.map((item) => {
                const disabled = item.id === "live" && !serverData.has_live_snapshot;
                const active = scenario === item.id;
                return (
                  <button
                    key={item.id}
                    type="button"
                    disabled={disabled}
                    onClick={() => handleSelectScenario(item.id)}
                    title={disabled ? "尚未检测到 last_statusline.json" : undefined}
                    className={`rounded-md px-2.5 py-1 text-[11px] font-medium transition ${
                      active
                        ? "bg-white/18 text-white shadow-2xs"
                        : "text-white/55 hover:text-white/90"
                    } disabled:cursor-not-allowed disabled:opacity-30`}
                  >
                    {item.label}
                  </button>
                );
              })}
            </div>

            <div className="hidden items-center gap-2 sm:flex">
              <input
                type="range"
                min={56}
                max={180}
                step={2}
                value={previewWidth}
                onChange={(e) => setPreviewWidth(Number(e.target.value))}
                className="h-1 w-24 cursor-pointer accent-blue-400"
                title="调整模拟终端宽度"
              />
              <span className="font-mono text-[11px] tabular-nums text-white/50">
                {preview?.terminal_width ?? previewWidth}c
              </span>
            </div>

            <span className="hidden font-mono text-[11px] text-white/35 md:inline">
              {resolvedTheme}
            </span>
          </div>

          <div className="flex items-center gap-1.5">
            {isDirty && (
              <button
                type="button"
                onClick={() => setShowDiffPopover((v) => !v)}
                className="inline-flex h-7 items-center gap-1.5 rounded-lg bg-amber-400/15 px-2.5 text-[11px] font-medium text-amber-300 transition hover:bg-amber-400/25"
              >
                <span className="h-1.5 w-1.5 rounded-full bg-amber-400" />
                {changedItems.length} 项未保存
              </button>
            )}
            {isDirty && (
              <button
                type="button"
                onClick={handleDiscard}
                title="撤销未保存修改"
                className="inline-flex h-7 items-center gap-1 rounded-lg bg-white/[0.07] px-2.5 text-[11px] font-medium text-white/75 transition hover:bg-white/15 hover:text-white"
              >
                <Undo2 className="h-3 w-3" />
                撤销
              </button>
            )}
            <button
              type="button"
              onClick={handleReset}
              disabled={resetting || (isDefault && !isDirty)}
              title="恢复全部默认配置"
              className="inline-flex h-7 items-center gap-1 rounded-lg bg-white/[0.07] px-2.5 text-[11px] font-medium text-white/75 transition hover:bg-white/15 hover:text-white disabled:cursor-not-allowed disabled:opacity-35"
            >
              <RotateCcw className="h-3 w-3" />
              默认
            </button>
            <button
              type="button"
              onClick={handleSave}
              disabled={saving || !isDirty}
              title="保存配置 (Ctrl/Cmd + S)"
              className="inline-flex h-7 items-center gap-1.5 rounded-lg bg-white px-3 text-[11px] font-semibold text-zinc-900 shadow-2xs transition hover:bg-zinc-200 disabled:cursor-not-allowed disabled:opacity-40"
            >
              <Save className="h-3 w-3" />
              {saving ? "保存中…" : "保存"}
            </button>
          </div>
        </div>

        <div className="overflow-x-auto px-5 py-4">
          <div className="min-w-max space-y-1.5 font-mono text-[13px] leading-relaxed">
            {(preview?.lines ?? []).length === 0 ? (
              <div className="text-white/40">暂无预览输出（请在下方添加模块）</div>
            ) : (
              preview!.lines.map((line, lineIdx) => (
                <div key={lineIdx} className="whitespace-pre">
                  {line.map((span: PreviewSpan, spanIdx: number) => {
                    const style = {
                      color: span.fg ?? "#e5e7eb",
                      backgroundColor: span.bg,
                      fontWeight: span.bold ? 600 : 400,
                      borderRadius: span.bg ? "3px" : undefined,
                      paddingTop: span.bg ? "1px" : undefined,
                      paddingBottom: span.bg ? "1px" : undefined,
                    };
                    const safeHref =
                      span.href && /^https?:\/\//i.test(span.href) ? span.href : undefined;
                    if (safeHref) {
                      return (
                        <a
                          key={spanIdx}
                          href={safeHref}
                          target="_blank"
                          rel="noreferrer"
                          title={safeHref}
                          style={style}
                          className="underline decoration-white/30 underline-offset-2 hover:decoration-white/80"
                        >
                          {span.text}
                        </a>
                      );
                    }
                    return (
                      <span key={spanIdx} style={style}>
                        {span.text}
                      </span>
                    );
                  })}
                </div>
              ))
            )}
          </div>
        </div>

        {showDiffPopover && changedItems.length > 0 && (
          <div className="flex flex-wrap items-center gap-1.5 border-t border-white/[0.08] bg-black/30 px-4 py-2 text-[11px]">
            {changedItems.map((item, i) => (
              <span
                key={i}
                className="inline-flex items-center gap-1 rounded-md bg-white/[0.08] px-2 py-0.5 text-white/85"
              >
                <span className="font-medium text-amber-300">{item.label}</span>
                <span className="font-mono text-white/60">{item.summary}</span>
              </span>
            ))}
          </div>
        )}
      </section>

      <div className="flex flex-wrap items-center justify-between gap-3 border-b border-gray-200 pb-1 dark:border-white/[0.08]">
        <div className="flex items-center gap-1">
          {[
            { id: "layout" as const, label: "布局与模块", icon: LayoutTemplate },
            { id: "appearance" as const, label: "外观与主题", icon: Palette },
            { id: "thresholds" as const, label: "阈值与系统", icon: Sliders },
          ].map(({ id, label, icon: Icon }) => {
            const active = activeTab === id;
            return (
              <button
                key={id}
                type="button"
                onClick={() => setActiveTab(id)}
                className={`relative inline-flex items-center gap-2 rounded-lg px-3.5 py-2 text-sm font-medium transition ${
                  active
                    ? "bg-zinc-900 text-white dark:bg-zinc-100 dark:text-zinc-900"
                    : "text-gray-600 hover:bg-gray-100 hover:text-gray-900 dark:text-gray-400 dark:hover:bg-white/[0.05] dark:hover:text-gray-100"
                }`}
              >
                <Icon className="h-4 w-4" />
                <span>{label}</span>
              </button>
            );
          })}
        </div>

        {agyEnabledDraft === false && (
          <span className="rounded-md bg-amber-50 px-2.5 py-1 text-xs font-medium text-amber-700 dark:bg-amber-500/15 dark:text-amber-300">
            提示：agy 状态栏当前在 settings.json 中已关闭
          </span>
        )}
      </div>

      {activeTab === "layout" && (
        <div className="space-y-5">
          <section className="card space-y-4 p-5">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div>
                <h2 className="text-sm font-semibold">模块排布</h2>
                <p className="mt-0.5 text-xs text-gray-500 dark:text-gray-400">
                  最多 6 行。拖动调整顺序或跨行，点击任意模块查看细粒度设置；移入「已隐藏」即自动关闭该模块
                </p>
              </div>
              {!isDefaultLayout && (
                <button
                  type="button"
                  onClick={resetLayoutOrder}
                  className="inline-flex h-7 items-center gap-1 rounded-lg border border-gray-200 px-2.5 text-xs font-medium text-gray-600 transition hover:bg-gray-100 dark:border-white/10 dark:text-gray-300 dark:hover:bg-white/[0.06]"
                >
                  <RotateCcw className="h-3 w-3" />
                  重置排布
                </button>
              )}
            </div>

            <div className="space-y-3">
              {draft.rows.map((row, index) =>
                renderDraggableZone(
                  rowZone(index),
                  `第 ${index + 1} 行`,
                  index === 0 ? "主信息行" : "附加行（› ）",
                  row,
                  () => removeLayoutRow(index)
                )
              )}
              {draft.rows.length === 0 && (
                <div className="rounded-xl border border-dashed border-gray-300 px-4 py-3 text-xs text-gray-400 dark:border-white/10">
                  还没有任何行，点击下方「添加一行」或从已隐藏模块中恢复
                </div>
              )}
              <button
                type="button"
                disabled={draft.rows.length >= MAX_LAYOUT_ROWS}
                onClick={addLayoutRow}
                className="inline-flex h-8 items-center gap-1 rounded-lg border border-dashed border-gray-300 px-3 text-xs font-medium text-gray-600 transition hover:border-blue-400 hover:text-blue-600 disabled:cursor-not-allowed disabled:opacity-40 dark:border-white/15 dark:text-gray-300"
              >
                <Plus className="h-3.5 w-3.5" />
                添加一行（{draft.rows.length}/{MAX_LAYOUT_ROWS}）
              </button>

              <div className="flex flex-col gap-2 pt-1 sm:flex-row sm:items-center">
                <div className="flex w-28 shrink-0 items-center gap-1.5 text-xs font-medium text-gray-400">
                  <EyeOff className="h-3.5 w-3.5" />
                  <span>已隐藏</span>
                </div>
                <div
                  onDragOver={(e) => {
                    e.preventDefault();
                    e.dataTransfer.dropEffect = "move";
                    if (!dropTarget || dropTarget.zone !== HIDDEN_ZONE) {
                      setDropTarget({ zone: HIDDEN_ZONE, index: 0 });
                    }
                  }}
                  onDrop={(e) => {
                    e.preventDefault();
                    const id = e.dataTransfer.getData("text/plain") || draggingId;
                    if (id && LAYOUT_MODULE_MAP[id]) moveLayoutModule(id, HIDDEN_ZONE);
                    clearDragState();
                  }}
                  className={`flex min-h-[40px] flex-1 flex-wrap items-center gap-1.5 rounded-xl border border-dashed px-2.5 py-1.5 transition-colors ${
                    dropTarget?.zone === HIDDEN_ZONE
                      ? "border-amber-500 bg-amber-50/70 dark:border-amber-400 dark:bg-amber-500/10"
                      : "border-gray-200/90 dark:border-white/[0.08]"
                  }`}
                >
                  {hiddenModules.length === 0 ? (
                    <span className="px-1 text-xs text-gray-400">
                      全部模块均已启用，拖到这里可隐藏
                    </span>
                  ) : (
                    hiddenModules.map((meta) => (
                      <div
                        key={meta.id}
                        draggable
                        onDragStart={(e) => {
                          e.dataTransfer.setData("text/plain", meta.id);
                          e.dataTransfer.effectAllowed = "move";
                          setDraggingId(meta.id);
                        }}
                        onDragEnd={clearDragState}
                        className="inline-flex cursor-grab select-none items-center gap-1.5 rounded-lg bg-gray-100 px-2.5 py-1 text-xs text-gray-600 transition hover:bg-gray-200/80 dark:bg-white/[0.06] dark:text-gray-300"
                      >
                        <span
                          className="h-1.5 w-1.5 rounded-full opacity-75"
                          style={{ backgroundColor: meta.dot }}
                        />
                        <span>{meta.label}</span>
                        <button
                          type="button"
                          onClick={() => moveLayoutModule(meta.id, rowZone(Math.min(meta.defaultRow, draft.rows.length)))}
                          title="恢复到默认行（没有该行则新建）"
                          className="rounded p-0.5 text-blue-600 hover:bg-blue-100/70 dark:text-blue-400 dark:hover:bg-blue-500/20"
                        >
                          <Plus className="h-3 w-3" />
                        </button>
                      </div>
                    ))
                  )}
                </div>
              </div>
            </div>
          </section>

          {selectedModuleId && LAYOUT_MODULE_MAP[selectedModuleId] && (
            <section className="card p-5">
              <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
                <div className="flex items-center gap-2">
                  <span
                    className="h-2.5 w-2.5 rounded-full"
                    style={{ backgroundColor: LAYOUT_MODULE_MAP[selectedModuleId].dot }}
                  />
                  <h3 className="text-sm font-semibold">
                    {LAYOUT_MODULE_MAP[selectedModuleId].label} · 细粒度设置
                  </h3>
                  <span className="text-xs text-gray-400">
                    {LAYOUT_MODULE_MAP[selectedModuleId].hint}
                  </span>
                </div>
                <span className="rounded bg-gray-100 px-2 py-0.5 font-mono text-[11px] text-gray-500 dark:bg-white/[0.06] dark:text-gray-400">
                  {placedIds.has(selectedModuleId) ? "已启用" : "已隐藏"}
                </span>
              </div>

              {selectedModuleId === "model" && (
                <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
                  <div className="flex items-center justify-between gap-3 rounded-lg border border-gray-100 px-3.5 py-2.5 dark:border-white/[0.06]">
                    <div>
                      <div className="text-xs font-medium">紧凑模型名</div>
                      <div className="text-[11px] text-gray-400">简化为 G4 Neon / Sonnet 4.6 等短名称</div>
                    </div>
                    <ToggleSwitch
                      checked={draft.compact_model_name}
                      onChange={(v) => updateDraft("compact_model_name", v)}
                      ariaLabel="切换紧凑模型名"
                    />
                  </div>
                  <div className="flex items-center justify-between gap-3 rounded-lg border border-gray-100 px-3.5 py-2.5 dark:border-white/[0.06]">
                    <div>
                      <div className="text-xs font-medium">模型变体标签</div>
                      <div className="text-[11px] text-gray-400">命中实验变体时高亮提示</div>
                    </div>
                    <ToggleSwitch
                      checked={draft.show_model_variant}
                      onChange={(v) => updateDraft("show_model_variant", v)}
                      ariaLabel="切换模型变体标签"
                    />
                  </div>
                </div>
              )}

              {selectedModuleId === "path" && (
                <div className="space-y-2.5">
                  <div className="flex items-center justify-between text-xs">
                    <span className="text-gray-600 dark:text-gray-300">目录显示层级</span>
                    <code className="rounded bg-gray-100 px-2 py-0.5 text-[11px] text-gray-700 dark:bg-white/[0.06] dark:text-gray-300">
                      {PATH_EXAMPLES[Math.min(draft.path_levels, 6) - 1]}
                    </code>
                  </div>
                  <div className="grid grid-cols-6 gap-1.5">
                    {[1, 2, 3, 4, 5, 6].map((lvl) => (
                      <button
                        key={lvl}
                        type="button"
                        onClick={() => updateDraft("path_levels", lvl)}
                        className={`h-8 rounded-lg font-mono text-xs font-medium transition ${
                          draft.path_levels === lvl
                            ? "bg-zinc-900 text-white dark:bg-zinc-100 dark:text-zinc-900"
                            : "bg-gray-100 text-gray-600 hover:bg-gray-200 dark:bg-white/[0.06] dark:text-gray-300 dark:hover:bg-white/10"
                        }`}
                      >
                        {lvl} 级
                      </button>
                    ))}
                  </div>
                </div>
              )}

              {selectedModuleId === "git" && (
                <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
                  <div className="flex items-center justify-between gap-3 rounded-lg border border-gray-100 px-3.5 py-2.5 dark:border-white/[0.06]">
                    <div>
                      <div className="text-xs font-medium">显示领先 / 落后</div>
                      <div className="text-[11px] text-gray-400">分支名后展示 ↑ahead / ↓behind</div>
                    </div>
                    <ToggleSwitch
                      checked={draft.show_git_ahead_behind}
                      onChange={(v) => updateDraft("show_git_ahead_behind", v)}
                      ariaLabel="切换 Git 领先与落后"
                    />
                  </div>
                  <label className="flex items-center justify-between gap-3 rounded-lg border border-gray-100 px-3.5 py-2.5 dark:border-white/[0.06]">
                    <div>
                      <div className="text-xs font-medium">Git 查询超时 (ms)</div>
                      <div className="text-[11px] text-gray-400">大仓库可适当调高，默认 150ms</div>
                    </div>
                    <input
                      type="number"
                      min={30}
                      max={2000}
                      step={10}
                      value={draft.git_timeout_ms}
                      onChange={(e) =>
                        updateDraft(
                          "git_timeout_ms",
                          Math.max(30, Math.min(2000, Number(e.target.value) || 150))
                        )
                      }
                      className="h-8 w-20 rounded-md border border-gray-200 bg-transparent px-2 text-right font-mono text-xs tabular-nums dark:border-white/10"
                    />
                  </label>
                </div>
              )}

              {selectedModuleId === "context" && (
                <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
                  <div className="flex items-center justify-between gap-3 rounded-lg border border-gray-100 px-3.5 py-2.5 dark:border-white/[0.06]">
                    <div>
                      <div className="text-xs font-medium">显示缓存命中率</div>
                      <div className="text-[11px] text-gray-400">进度条旁展示 Prompt Cache 命中率</div>
                    </div>
                    <ToggleSwitch
                      checked={draft.show_cache_hit}
                      onChange={(v) => updateDraft("show_cache_hit", v)}
                      ariaLabel="切换缓存命中率"
                    />
                  </div>
                  <div className="flex items-center justify-between gap-3 rounded-lg border border-gray-100 px-3.5 py-2.5 dark:border-white/[0.06]">
                    <div>
                      <div className="text-xs font-medium">进度条样式</div>
                      <div className="text-[11px] text-gray-400">实时切换终端字符风格</div>
                    </div>
                    <div className="flex gap-1">
                      {BAR_STYLES.map((s) => (
                        <button
                          key={s.id}
                          type="button"
                          onClick={() => updateDraft("bar_style", s.id)}
                          title={s.label}
                          className={`rounded-md px-2 py-1 font-mono text-xs transition ${
                            draft.bar_style === s.id
                              ? "bg-zinc-900 text-white dark:bg-zinc-100 dark:text-zinc-900"
                              : "bg-gray-100 text-gray-600 hover:bg-gray-200 dark:bg-white/[0.06] dark:text-gray-300"
                          }`}
                        >
                          {s.glyph.slice(0, 3)}
                        </button>
                      ))}
                    </div>
                  </div>
                </div>
              )}

              {selectedModuleId === "quota" && (
                <div className="flex items-center justify-between gap-3 rounded-lg border border-gray-100 px-3.5 py-2.5 dark:border-white/[0.06]">
                  <div>
                    <div className="text-xs font-medium">配额重置倒计时</div>
                    <div className="text-[11px] text-gray-400">在 5h / 7d 额度旁展示距离下次恢复的剩余时间</div>
                  </div>
                  <ToggleSwitch
                    checked={draft.show_quota_reset}
                    onChange={(v) => updateDraft("show_quota_reset", v)}
                    ariaLabel="切换配额重置倒计时"
                  />
                </div>
              )}

              {selectedModuleId === "mode" && (
                <div className="flex items-center justify-between gap-3 rounded-lg border border-gray-100 px-3.5 py-2.5 dark:border-white/[0.06]">
                  <div>
                    <div className="text-xs font-medium">默认模式也显示标签</div>
                    <div className="text-[11px] text-gray-400">默认状态下依然展示 default 徽章</div>
                  </div>
                  <ToggleSwitch
                    checked={draft.show_default_mode}
                    onChange={(v) => updateDraft("show_default_mode", v)}
                    ariaLabel="切换默认模式标签"
                  />
                </div>
              )}

              {selectedModuleId === "status" && (
                <div className="flex items-center justify-between gap-3 rounded-lg border border-gray-100 px-3.5 py-2.5 dark:border-white/[0.06]">
                  <div>
                    <div className="text-xs font-medium">沙箱关闭时提示 sbx off</div>
                    <div className="text-[11px] text-gray-400">关闭沙箱时以柔和标签提醒</div>
                  </div>
                  <ToggleSwitch
                    checked={draft.show_sandbox_when_off}
                    onChange={(v) => updateDraft("show_sandbox_when_off", v)}
                    ariaLabel="切换沙箱关闭提示"
                  />
                </div>
              )}

              {selectedModuleId === "activity" && (
                <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
                  <label className="flex items-center justify-between gap-3 rounded-lg border border-gray-100 px-3.5 py-2.5 dark:border-white/[0.06]">
                    <div>
                      <div className="text-xs font-medium">同时显示工具上限</div>
                      <div className="text-[11px] text-gray-400">超出后折叠为 +N</div>
                    </div>
                    <input
                      type="number"
                      min={0}
                      max={12}
                      value={draft.tools_max_visible}
                      onChange={(e) =>
                        updateDraft(
                          "tools_max_visible",
                          Math.max(0, Math.min(12, Number(e.target.value) || 0))
                        )
                      }
                      className="h-8 w-16 rounded-md border border-gray-200 bg-transparent px-2 text-right font-mono text-xs tabular-nums dark:border-white/10"
                    />
                  </label>
                  <label className="flex items-center justify-between gap-3 rounded-lg border border-gray-100 px-3.5 py-2.5 dark:border-white/[0.06]">
                    <div>
                      <div className="text-xs font-medium">子代理显示上限</div>
                      <div className="text-[11px] text-gray-400">控制并发子代理条目数</div>
                    </div>
                    <input
                      type="number"
                      min={0}
                      max={8}
                      value={draft.agents_max_visible}
                      onChange={(e) =>
                        updateDraft(
                          "agents_max_visible",
                          Math.max(0, Math.min(8, Number(e.target.value) || 0))
                        )
                      }
                      className="h-8 w-16 rounded-md border border-gray-200 bg-transparent px-2 text-right font-mono text-xs tabular-nums dark:border-white/10"
                    />
                  </label>
                </div>
              )}

              {(selectedModuleId === "state" ||
                selectedModuleId === "account" ||
                selectedModuleId === "image_quota" ||
                selectedModuleId === "server") && (
                <div className="text-xs text-gray-500 dark:text-gray-400">
                  {selectedModuleId === "account" &&
                    "读取本地账号缓存显示 @邮箱前缀，零网络开销；拖入/移出布局行即可控制开关。"}
                  {selectedModuleId === "image_quota" &&
                    "展示当前账号的图片生成共享额度（img xx%），告警颜色共用「阈值与系统」中的配额阈值。"}
                  {selectedModuleId === "server" &&
                    "检测到 agy-tools serve 运行时显示 ● :端口，终端支持 OSC 8 超链接点击直达面板。"}
                  {selectedModuleId === "state" &&
                    "展示当前会话运行阶段（READY / THINK / WORK / WAIT），拖入/移出布局行即可控制开关。"}
                </div>
              )}
            </section>
          )}

          <section className="card overflow-hidden">
            <div className="border-b border-gray-100 px-5 py-3.5 dark:border-white/[0.06]">
              <h2 className="text-sm font-semibold">全部显示细节开关</h2>
            </div>
            <div className="grid grid-cols-1 divide-y divide-gray-100 md:grid-cols-2 md:divide-y-0 dark:divide-white/[0.06]">
              {MODULE_TOGGLES.map((item, idx) => {
                const checked = Boolean(draft[item.key]);
                return (
                  <div
                    key={item.key}
                    className={`flex items-center justify-between gap-4 px-5 py-3.5 transition hover:bg-gray-50/70 dark:hover:bg-white/[0.02] ${
                      idx >= 2 ? "md:border-t md:border-gray-100 dark:md:border-white/[0.06]" : ""
                    } ${idx % 2 === 1 ? "md:border-l md:border-gray-100 dark:md:border-white/[0.06]" : ""}`}
                  >
                    <div className="min-w-0">
                      <div className="text-[13px] font-medium text-gray-900 dark:text-gray-100">
                        {item.title}
                      </div>
                      <div className="mt-0.5 text-xs text-gray-500 dark:text-gray-400">
                        {item.desc}
                      </div>
                    </div>
                    <ToggleSwitch
                      checked={checked}
                      onChange={(v) => updateDraft(item.key, v as never)}
                      ariaLabel={`切换${item.title}`}
                    />
                  </div>
                );
              })}
            </div>
          </section>
        </div>
      )}

      {activeTab === "appearance" && (
        <div className="space-y-5">
          <section className="card space-y-4 p-5">
            <div>
              <h2 className="text-sm font-semibold">配色主题</h2>
              <p className="mt-0.5 text-xs text-gray-500 dark:text-gray-400">
                选择终端色板，或自动跟随 agy 的 colorScheme 设置
              </p>
            </div>

            <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-5">
              {THEME_OPTIONS.map((t) => {
                const active = draft.theme === t.id;
                return (
                  <button
                    key={t.id}
                    type="button"
                    onClick={() => updateDraft("theme", t.id)}
                    className={`overflow-hidden rounded-xl border text-left transition ${
                      active
                        ? "border-zinc-900 ring-2 ring-zinc-900/15 dark:border-zinc-200 dark:ring-white/20"
                        : "border-gray-200 hover:border-gray-300 dark:border-white/[0.08] dark:hover:border-white/20"
                    }`}
                  >
                    <div
                      className="flex h-11 items-center justify-between px-3"
                      style={{ backgroundColor: t.terminalBg }}
                    >
                      <div className="flex items-center gap-1.5">
                        {t.swatches.map((hex, i) => (
                          <span
                            key={i}
                            className="h-3 w-3 rounded-full"
                            style={{ backgroundColor: hex }}
                          />
                        ))}
                      </div>
                      {active && (
                        <span className="flex h-4 w-4 items-center justify-center rounded-full bg-white text-zinc-900">
                          <Check className="h-2.5 w-2.5" />
                        </span>
                      )}
                    </div>
                    <div className="p-3">
                      <div className="flex items-center gap-1 text-xs font-semibold">
                        <span className="truncate">{t.label}</span>
                        {t.id === "auto" && (
                          <Sparkles className="h-3 w-3 shrink-0 text-blue-500" />
                        )}
                      </div>
                      <div className="mt-0.5 text-[11px] text-gray-500 dark:text-gray-400">
                        {t.desc}
                      </div>
                    </div>
                  </button>
                );
              })}
            </div>
          </section>

          <div className="grid grid-cols-1 gap-5 lg:grid-cols-2">
            <section className="card space-y-4 p-5">
              <div>
                <h2 className="text-sm font-semibold">进度条样式</h2>
                <p className="mt-0.5 text-xs text-gray-500 dark:text-gray-400">
                  用于上下文占用率的可视化进度条字符
                </p>
              </div>
              <div className="grid grid-cols-2 gap-2.5">
                {BAR_STYLES.map((style) => {
                  const active = draft.bar_style === style.id;
                  return (
                    <button
                      key={style.id}
                      type="button"
                      onClick={() => updateDraft("bar_style", style.id)}
                      className={`rounded-xl border px-4 py-3 text-left transition ${
                        active
                          ? "border-zinc-900 bg-zinc-50 text-zinc-900 ring-1 ring-zinc-900/20 dark:border-zinc-200 dark:bg-white/[0.06] dark:text-zinc-100"
                          : "border-gray-200 hover:bg-gray-50 dark:border-white/[0.08] dark:hover:bg-white/[0.03]"
                      }`}
                    >
                      <div className="font-mono text-base tracking-widest">{style.glyph}</div>
                      <div className="mt-1 text-xs opacity-80">{style.label}</div>
                    </button>
                  );
                })}
              </div>
            </section>

            <section className="card divide-y divide-gray-100 p-5 dark:divide-white/[0.06]">
              <div className="flex items-center justify-between gap-4 pb-4">
                <div>
                  <div className="text-sm font-semibold">紧凑模型名</div>
                  <div className="mt-0.5 text-xs text-gray-500 dark:text-gray-400">
                    将完整模型名简化为 G4 Neon / Sonnet 4.6 等短名称
                  </div>
                </div>
                <ToggleSwitch
                  checked={draft.compact_model_name}
                  onChange={(v) => updateDraft("compact_model_name", v)}
                  ariaLabel="切换紧凑模型名"
                />
              </div>

              <div className="flex items-center justify-between gap-4 py-4">
                <div>
                  <div className="text-sm font-semibold">模型变体识别标签</div>
                  <div className="mt-0.5 text-xs text-gray-500 dark:text-gray-400">
                    命中后端实验变体（如 control / t1 / n / trial）时在模型名旁高亮显示
                  </div>
                </div>
                <ToggleSwitch
                  checked={draft.show_model_variant}
                  onChange={(v) => updateDraft("show_model_variant", v)}
                  ariaLabel="切换模型变体识别标签"
                />
              </div>

              <div className="space-y-3 pt-4">
                <div className="flex items-center justify-between gap-2">
                  <div>
                    <div className="text-sm font-semibold">项目路径显示层级</div>
                    <div className="mt-0.5 text-xs text-gray-500 dark:text-gray-400">
                      控制路径模块最多展示几级目录名
                    </div>
                  </div>
                  <code className="rounded bg-gray-100 px-2 py-0.5 text-xs text-gray-700 dark:bg-white/[0.06] dark:text-gray-300">
                    {PATH_EXAMPLES[Math.min(draft.path_levels, 6) - 1]}
                  </code>
                </div>
                <div className="grid grid-cols-6 gap-1.5">
                  {[1, 2, 3, 4, 5, 6].map((lvl) => (
                    <button
                      key={lvl}
                      type="button"
                      onClick={() => updateDraft("path_levels", lvl)}
                      className={`h-8 rounded-lg font-mono text-xs font-medium transition ${
                        draft.path_levels === lvl
                          ? "bg-zinc-900 text-white dark:bg-zinc-100 dark:text-zinc-900"
                          : "bg-gray-100 text-gray-600 hover:bg-gray-200 dark:bg-white/[0.06] dark:text-gray-300 dark:hover:bg-white/10"
                      }`}
                    >
                      {lvl} 级
                    </button>
                  ))}
                </div>
              </div>
            </section>
          </div>
        </div>
      )}

      {activeTab === "thresholds" && (
        <div className="space-y-5">
          <div className="grid grid-cols-1 gap-5 lg:grid-cols-2">
            <section className="card space-y-4 p-5">
              <div className="flex items-center justify-between">
                <div className="flex items-center gap-2">
                  <Gauge className="h-4 w-4 text-blue-600 dark:text-blue-400" />
                  <h2 className="text-sm font-semibold">上下文占用告警</h2>
                </div>
                {scenario !== "alert" && (
                  <button
                    type="button"
                    onClick={() => handleSelectScenario("alert")}
                    className="text-xs font-medium text-blue-600 hover:underline dark:text-blue-400"
                  >
                    切到告警场景预览 →
                  </button>
                )}
              </div>

              <div className="flex h-2 w-full overflow-hidden rounded-full bg-gray-200 dark:bg-white/10">
                <div
                  className="bg-emerald-500 transition-all"
                  style={{ width: `${draft.context_warn_pct}%` }}
                />
                <div
                  className="bg-amber-400 transition-all"
                  style={{
                    width: `${Math.max(0, draft.context_crit_pct - draft.context_warn_pct)}%`,
                  }}
                />
                <div
                  className="bg-rose-500 transition-all"
                  style={{ width: `${Math.max(0, 100 - draft.context_crit_pct)}%` }}
                />
              </div>

              <div className="grid grid-cols-2 gap-4 pt-1">
                <label className="space-y-1.5">
                  <div className="flex justify-between text-xs">
                    <span className="text-amber-600 dark:text-amber-400">告警 Warn</span>
                    <span className="font-mono font-semibold tabular-nums">
                      {Math.round(draft.context_warn_pct)}%
                    </span>
                  </div>
                  <input
                    type="range"
                    min={10}
                    max={95}
                    step={1}
                    value={Math.round(draft.context_warn_pct)}
                    onChange={(e) => updateDraft("context_warn_pct", Number(e.target.value))}
                    className="h-1.5 w-full cursor-pointer accent-amber-500"
                  />
                </label>

                <label className="space-y-1.5">
                  <div className="flex justify-between text-xs">
                    <span className="text-rose-600 dark:text-rose-400">危险 Crit</span>
                    <span className="font-mono font-semibold tabular-nums">
                      {Math.round(draft.context_crit_pct)}%
                    </span>
                  </div>
                  <input
                    type="range"
                    min={15}
                    max={100}
                    step={1}
                    value={Math.round(draft.context_crit_pct)}
                    onChange={(e) => updateDraft("context_crit_pct", Number(e.target.value))}
                    className="h-1.5 w-full cursor-pointer accent-rose-500"
                  />
                </label>
              </div>
            </section>

            <section className="card space-y-4 p-5">
              <div className="flex items-center justify-between">
                <div className="flex items-center gap-2">
                  <Gauge className="h-4 w-4 text-rose-500" />
                  <h2 className="text-sm font-semibold">配额剩余告警</h2>
                </div>
                <span className="text-xs text-gray-400">含 5h / 7d / 图片额度</span>
              </div>

              <div className="flex h-2 w-full overflow-hidden rounded-full bg-gray-200 dark:bg-white/10">
                <div
                  className="bg-rose-500 transition-all"
                  style={{ width: `${draft.quota_crit_pct}%` }}
                />
                <div
                  className="bg-amber-400 transition-all"
                  style={{
                    width: `${Math.max(0, draft.quota_warn_pct - draft.quota_crit_pct)}%`,
                  }}
                />
                <div
                  className="bg-emerald-500 transition-all"
                  style={{ width: `${Math.max(0, 100 - draft.quota_warn_pct)}%` }}
                />
              </div>

              <div className="grid grid-cols-2 gap-4 pt-1">
                <label className="space-y-1.5">
                  <div className="flex justify-between text-xs">
                    <span className="text-rose-600 dark:text-rose-400">危险 Crit (≤)</span>
                    <span className="font-mono font-semibold tabular-nums">
                      {Math.round(draft.quota_crit_pct)}%
                    </span>
                  </div>
                  <input
                    type="range"
                    min={0}
                    max={80}
                    step={1}
                    value={Math.round(draft.quota_crit_pct)}
                    onChange={(e) => updateDraft("quota_crit_pct", Number(e.target.value))}
                    className="h-1.5 w-full cursor-pointer accent-rose-500"
                  />
                </label>

                <label className="space-y-1.5">
                  <div className="flex justify-between text-xs">
                    <span className="text-amber-600 dark:text-amber-400">告警 Warn (≤)</span>
                    <span className="font-mono font-semibold tabular-nums">
                      {Math.round(draft.quota_warn_pct)}%
                    </span>
                  </div>
                  <input
                    type="range"
                    min={5}
                    max={95}
                    step={1}
                    value={Math.round(draft.quota_warn_pct)}
                    onChange={(e) => updateDraft("quota_warn_pct", Number(e.target.value))}
                    className="h-1.5 w-full cursor-pointer accent-amber-500"
                  />
                </label>
              </div>
            </section>
          </div>

          <section className="card divide-y divide-gray-100 p-5 dark:divide-white/[0.06]">
            {agyEnabledDraft !== null && (
              <div className="flex items-center justify-between gap-4 pb-4">
                <div className="flex items-start gap-2.5">
                  <Power className="mt-0.5 h-4 w-4 text-gray-400" />
                  <div>
                    <div className="text-sm font-semibold">agy 状态栏总开关</div>
                    <div className="mt-0.5 text-xs text-gray-500 dark:text-gray-400">
                      同步控制 <code className="text-[11px]">{serverData.settings_path}</code> 中的{" "}
                      <code className="text-[11px]">statusLine.enabled</code>
                    </div>
                  </div>
                </div>
                <ToggleSwitch
                  checked={agyEnabledDraft}
                  onChange={setAgyEnabledDraft}
                  ariaLabel="切换 agy 状态栏总开关"
                />
              </div>
            )}

            <div className="grid grid-cols-1 gap-4 py-4 sm:grid-cols-3">
              <label className="space-y-1.5">
                <span className="block text-xs font-semibold">活动行工具上限</span>
                <input
                  type="number"
                  min={0}
                  max={12}
                  value={draft.tools_max_visible}
                  onChange={(e) =>
                    updateDraft(
                      "tools_max_visible",
                      Math.max(0, Math.min(12, Number(e.target.value) || 0))
                    )
                  }
                  className="h-9 w-full rounded-lg border border-gray-200 bg-transparent px-3 font-mono text-xs tabular-nums focus:border-blue-500 focus:outline-none dark:border-white/10"
                />
              </label>

              <label className="space-y-1.5">
                <span className="block text-xs font-semibold">子代理显示上限</span>
                <input
                  type="number"
                  min={0}
                  max={8}
                  value={draft.agents_max_visible}
                  onChange={(e) =>
                    updateDraft(
                      "agents_max_visible",
                      Math.max(0, Math.min(8, Number(e.target.value) || 0))
                    )
                  }
                  className="h-9 w-full rounded-lg border border-gray-200 bg-transparent px-3 font-mono text-xs tabular-nums focus:border-blue-500 focus:outline-none dark:border-white/10"
                />
              </label>

              <label className="space-y-1.5">
                <span className="block text-xs font-semibold">Git 查询超时 (ms)</span>
                <input
                  type="number"
                  min={30}
                  max={2000}
                  step={10}
                  value={draft.git_timeout_ms}
                  onChange={(e) =>
                    updateDraft(
                      "git_timeout_ms",
                      Math.max(30, Math.min(2000, Number(e.target.value) || 150))
                    )
                  }
                  className="h-9 w-full rounded-lg border border-gray-200 bg-transparent px-3 font-mono text-xs tabular-nums focus:border-blue-500 focus:outline-none dark:border-white/10"
                />
              </label>
            </div>

            <div className="flex items-center justify-between gap-4 py-4">
              <div>
                <div className="text-sm font-semibold">旁路遥测记录</div>
                <div className="mt-0.5 text-xs text-gray-500 dark:text-gray-400">
                  配额或缓存变化时写入本地遥测日志，供仪表盘用量与趋势统计使用
                </div>
              </div>
              <ToggleSwitch
                checked={draft.telemetry_enabled}
                onChange={(v) => updateDraft("telemetry_enabled", v)}
                ariaLabel="切换旁路遥测记录"
              />
            </div>

            <div className="space-y-2.5 pt-4">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex items-center gap-2 text-xs text-gray-500 dark:text-gray-400">
                  <Code2 className="h-3.5 w-3.5" />
                  <span>配置文件：</span>
                  <code className="rounded bg-gray-100 px-1.5 py-0.5 text-[11px] text-gray-700 dark:bg-white/[0.06] dark:text-gray-300">
                    {serverData.config_path}
                  </code>
                </div>
                <div className="flex items-center gap-2">
                  <button
                    type="button"
                    onClick={() => setShowRawJson((v) => !v)}
                    className="inline-flex items-center gap-1 rounded-lg border border-gray-200 px-2.5 py-1 text-xs font-medium text-gray-600 transition hover:bg-gray-100 dark:border-white/10 dark:text-gray-300 dark:hover:bg-white/[0.06]"
                  >
                    {showRawJson ? "收起 JSON" : "查看 JSON"}
                  </button>
                  <button
                    type="button"
                    onClick={handleCopyJson}
                    className="inline-flex items-center gap-1 rounded-lg border border-gray-200 px-2.5 py-1 text-xs font-medium text-gray-600 transition hover:bg-gray-100 dark:border-white/10 dark:text-gray-300 dark:hover:bg-white/[0.06]"
                  >
                    {copiedJson ? (
                      <>
                        <Check className="h-3.5 w-3.5 text-emerald-500" />
                        已复制
                      </>
                    ) : (
                      <>
                        <Copy className="h-3.5 w-3.5" />
                        复制 JSON
                      </>
                    )}
                  </button>
                </div>
              </div>
              {showRawJson && (
                <pre className="max-h-56 overflow-auto rounded-xl bg-zinc-900 p-3.5 font-mono text-xs leading-relaxed text-zinc-200">
                  {JSON.stringify(draft, null, 2)}
                </pre>
              )}
            </div>
          </section>
        </div>
      )}
    </div>
  );
}
