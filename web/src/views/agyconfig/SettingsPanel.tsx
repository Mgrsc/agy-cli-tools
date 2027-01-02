import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Loader2, Save, X } from "lucide-react";
import {
  AgyEnvVar,
  AgySettingsOptions,
  AgySettingsResponse,
  AgyShellHook,
  CompactAnalysis,
  api,
} from "../../api";
import { COMPACT_VAR, EnvSection } from "./EnvSection";
import { ModelCombobox } from "./ModelCombobox";
import { WarmupSchedulePanel } from "../../components/quota/WarmupSchedulePanel";
import { pushToast } from "../../lib/toast";
import {
  Badge,
  BackupsList,
  ChipList,
  Field,
  SectionCard,
  StatTile,
  errMsg,
  ghostBtn,
  inputCls,
  primaryBtn,
} from "./shared";

const FLASH_AUTO_DISMISS_MS = 4000;

type SectionId = "models" | "safety" | "appearance" | "editor" | "env" | "warmup";

const SECTIONS: Array<{ id: SectionId; label: string }> = [
  { id: "models", label: "模型与编排" },
  { id: "safety", label: "执行与安全" },
  { id: "appearance", label: "外观与通知" },
  { id: "editor", label: "编辑器与会话" },
  { id: "env", label: "环境变量" },
  { id: "warmup", label: "自动预热" },
];

const PATCH_KEY_SECTION: Record<string, Exclude<SectionId, "env" | "warmup">> = {
  model: "models",
  modelProvider: "models",
  "orchestrator.planner": "models",
  "orchestrator.executor": "models",
  useG1Credits: "models",
  agentMode: "safety",
  toolPermission: "safety",
  artifactReviewPolicy: "safety",
  enableTerminalSandbox: "safety",
  allowNonWorkspaceAccess: "safety",
  "permissions.allow": "safety",
  "permissions.ask": "safety",
  "permissions.deny": "safety",
  colorScheme: "appearance",
  lightColorScheme: "appearance",
  darkColorScheme: "appearance",
  altScreenMode: "appearance",
  showThinking: "appearance",
  runningLightSpeed: "appearance",
  usageIndicators: "appearance",
  hideActiveItems: "appearance",
  notifications: "appearance",
  showTips: "appearance",
  showFeedbackSurvey: "appearance",
  editor: "editor",
  editorMode: "editor",
  vimInsertFirst: "editor",
  copyOnSelect: "editor",
  queuedMessages: "editor",
  pickerGrouping: "editor",
  clearScrollbackOnResize: "editor",
  disableSlashCommands: "editor",
  historySize: "editor",
  useTerminalCursor: "editor",
  agentViewOnStart: "editor",
  sharedServer: "editor",
};

const AGENT_MODES = [
  { value: "", label: "（默认）" },
  { value: "accept-edits", label: "accept-edits · 自动接受文件编辑" },
  { value: "auto", label: "auto · 全自动执行（按权限策略）" },
  { value: "plan", label: "plan · 仅规划不改代码" },
];

const TOOL_PERMISSIONS = [
  { value: "", label: "（默认）" },
  { value: "request-review", label: "request-review · 写文件与命令前请求审阅" },
  { value: "proceed-in-sandbox", label: "proceed-in-sandbox · 沙箱内自动放行，出沙箱需确认" },
  { value: "always-proceed", label: "always-proceed · 自动执行所有工具" },
  { value: "strict", label: "strict · 每次工具调用都需确认" },
];

const ARTIFACT_REVIEW_POLICIES = [
  { value: "", label: "（默认）" },
  { value: "asks-for-review", label: "asks-for-review · 产物需人工审阅" },
  { value: "agent-decides", label: "agent-decides · 由 Agent 自主决定" },
  { value: "always-proceed", label: "always-proceed · 始终自动继续" },
];

const MODEL_PROVIDERS = [
  { value: "", label: "（默认自动）" },
  { value: "gemini", label: "gemini · 强制使用 Gemini Provider" },
];

const RUNNING_LIGHT_SPEEDS = [
  { value: "", label: "（默认）" },
  { value: "fast", label: "fast · 快速" },
  { value: "medium", label: "medium · 中速" },
  { value: "slow", label: "slow · 慢速" },
  { value: "off", label: "off · 关闭动画" },
];

const ALT_SCREEN_MODES = [
  { value: "", label: "（默认）" },
  { value: "default", label: "default · 默认" },
  { value: "always", label: "always · 始终启用备用屏幕" },
  { value: "never", label: "never · 禁用备用屏幕" },
];

const EDITOR_MODES = [
  { value: "", label: "（默认）" },
  { value: "default", label: "default · 标准键位" },
  { value: "vim", label: "vim · Vim 模态编辑" },
];

const QUEUED_MESSAGE_MODES = [
  { value: "", label: "（默认）" },
  { value: "queue", label: "queue · 排队等待当前轮完成" },
  { value: "send-immediately", label: "send-immediately · 立即插入发送" },
];

const PICKER_GROUPINGS = [
  { value: "", label: "（默认）" },
  { value: "grouped", label: "grouped · 按类型分组" },
  { value: "none", label: "none · 平铺展示" },
];

const SHARED_SERVER_MODES = [
  { value: "", label: "（默认）" },
  { value: "off", label: "off · 独立进程" },
  { value: "attach", label: "attach · 仅连接已运行的共享服务" },
  { value: "auto-start", label: "auto-start · 自动启动并共享服务" },
];

const USAGE_INDICATOR_ITEMS = [
  { id: "context", label: "context · 上下文占比" },
  { id: "quota", label: "quota · 剩余配额" },
  { id: "reset", label: "reset · 重置倒计时" },
];

const SCHEME_SWATCHES: Record<string, { bg: string; accent: string; label: string }> = {
  terminal: { bg: "#1e1f24", accent: "#a1a1aa", label: "terminal · 跟随终端" },
  light: { bg: "#f8fafc", accent: "#334155", label: "light · 浅色" },
  "solarized light": { bg: "#fdf6e3", accent: "#268bd2", label: "solarized light" },
  "colorblind-friendly light": { bg: "#f8fafc", accent: "#0072b2", label: "colorblind-friendly light" },
  dark: { bg: "#141519", accent: "#e4e4e7", label: "dark · 深色" },
  "solarized dark": { bg: "#002b36", accent: "#2aa198", label: "solarized dark" },
  "colorblind-friendly dark": { bg: "#141519", accent: "#56b4e9", label: "colorblind-friendly dark" },
  "tokyo night": { bg: "#1a1b26", accent: "#7aa2f7", label: "tokyo night" },
  adaptive: { bg: "#27272a", accent: "#f59e0b", label: "adaptive · 自动切换浅/深色" },
};

type TriBool = "" | "true" | "false";

interface FlashState {
  kind: "ok" | "error";
  text: string;
}

interface SettingsDraft {
  model: string;
  modelProvider: string;
  planner: string;
  executor: string;
  useG1Credits: TriBool;
  agentMode: string;
  toolPermission: string;
  artifactReviewPolicy: string;
  enableTerminalSandbox: TriBool;
  allowNonWorkspaceAccess: TriBool;
  allow: string[];
  ask: string[];
  deny: string[];
  colorScheme: string;
  lightColorScheme: string;
  darkColorScheme: string;
  altScreenMode: string;
  showThinking: TriBool;
  runningLightSpeed: string;
  usageIndicators: string[];
  usageIndicatorsSet: boolean;
  hideActiveItems: TriBool;
  notifications: TriBool;
  showTips: TriBool;
  showFeedbackSurvey: TriBool;
  editor: string;
  editorMode: string;
  vimInsertFirst: TriBool;
  copyOnSelect: TriBool;
  queuedMessages: string;
  pickerGrouping: string;
  clearScrollbackOnResize: TriBool;
  disableSlashCommands: TriBool;
  historySize: string;
  useTerminalCursor: TriBool;
  agentViewOnStart: TriBool;
  sharedServer: string;
}

const toTri = (v: boolean | undefined): TriBool =>
  v === undefined ? "" : v ? "true" : "false";

function toDraft(res: AgySettingsResponse): SettingsDraft {
  const s = res.settings;
  return {
    model: s.model ?? "",
    modelProvider: s.modelProvider ?? "",
    planner: s.orchestrator?.planner ?? "",
    executor: s.orchestrator?.executor ?? "",
    useG1Credits: toTri(s.useG1Credits),
    agentMode: s.agentMode ?? "",
    toolPermission: s.toolPermission ?? "",
    artifactReviewPolicy: s.artifactReviewPolicy ?? "",
    enableTerminalSandbox: toTri(s.enableTerminalSandbox),
    allowNonWorkspaceAccess: toTri(s.allowNonWorkspaceAccess),
    allow: s.permissions?.allow ?? [],
    ask: s.permissions?.ask ?? [],
    deny: s.permissions?.deny ?? [],
    colorScheme: s.colorScheme ?? "",
    lightColorScheme: s.lightColorScheme ?? "",
    darkColorScheme: s.darkColorScheme ?? "",
    altScreenMode: s.altScreenMode ?? "",
    showThinking: toTri(s.showThinking),
    runningLightSpeed: s.runningLightSpeed ?? "",
    usageIndicators: s.usageIndicators ?? [],
    usageIndicatorsSet: Array.isArray(s.usageIndicators),
    hideActiveItems: toTri(s.hideActiveItems),
    notifications: toTri(s.notifications),
    showTips: toTri(s.showTips),
    showFeedbackSurvey: toTri(s.showFeedbackSurvey),
    editor: s.editor ?? "",
    editorMode: s.editorMode ?? "",
    vimInsertFirst: toTri(s.vimInsertFirst),
    copyOnSelect: toTri(s.copyOnSelect),
    queuedMessages: s.queuedMessages ?? "",
    pickerGrouping: s.pickerGrouping ?? "",
    clearScrollbackOnResize: toTri(s.clearScrollbackOnResize),
    disableSlashCommands: toTri(s.disableSlashCommands),
    historySize: s.historySize !== undefined ? String(s.historySize) : "",
    useTerminalCursor: toTri(s.useTerminalCursor),
    agentViewOnStart: toTri(s.agentViewOnStart),
    sharedServer: s.sharedServer ?? "",
  };
}

const sameList = (a: string[], b: string[]) => a.length === b.length && a.every((v, i) => v === b[i]);

function buildPatch(saved: SettingsDraft, draft: SettingsDraft): Record<string, unknown> {
  const patch: Record<string, unknown> = {};
  const textKeys: Array<[string, keyof SettingsDraft]> = [
    ["model", "model"],
    ["modelProvider", "modelProvider"],
    ["orchestrator.planner", "planner"],
    ["orchestrator.executor", "executor"],
    ["agentMode", "agentMode"],
    ["toolPermission", "toolPermission"],
    ["artifactReviewPolicy", "artifactReviewPolicy"],
    ["colorScheme", "colorScheme"],
    ["lightColorScheme", "lightColorScheme"],
    ["darkColorScheme", "darkColorScheme"],
    ["altScreenMode", "altScreenMode"],
    ["runningLightSpeed", "runningLightSpeed"],
    ["editor", "editor"],
    ["editorMode", "editorMode"],
    ["queuedMessages", "queuedMessages"],
    ["pickerGrouping", "pickerGrouping"],
    ["sharedServer", "sharedServer"],
  ];
  for (const [key, field] of textKeys) {
    if (saved[field] !== draft[field]) {
      const value = String(draft[field]).trim();
      patch[key] = value === "" ? null : value;
    }
  }

  const boolKeys: Array<[string, keyof SettingsDraft]> = [
    ["useG1Credits", "useG1Credits"],
    ["enableTerminalSandbox", "enableTerminalSandbox"],
    ["allowNonWorkspaceAccess", "allowNonWorkspaceAccess"],
    ["showThinking", "showThinking"],
    ["hideActiveItems", "hideActiveItems"],
    ["notifications", "notifications"],
    ["showTips", "showTips"],
    ["showFeedbackSurvey", "showFeedbackSurvey"],
    ["vimInsertFirst", "vimInsertFirst"],
    ["copyOnSelect", "copyOnSelect"],
    ["clearScrollbackOnResize", "clearScrollbackOnResize"],
    ["disableSlashCommands", "disableSlashCommands"],
    ["useTerminalCursor", "useTerminalCursor"],
    ["agentViewOnStart", "agentViewOnStart"],
  ];
  for (const [key, field] of boolKeys) {
    if (saved[field] !== draft[field]) {
      const val = draft[field] as TriBool;
      patch[key] = val === "" ? null : val === "true";
    }
  }

  if (saved.historySize !== draft.historySize) {
    const trimmed = draft.historySize.trim();
    patch.historySize = trimmed === "" ? null : Number(trimmed);
  }
  if (!sameList(saved.allow, draft.allow)) {
    patch["permissions.allow"] = draft.allow.length ? draft.allow : null;
  }
  if (!sameList(saved.ask, draft.ask)) {
    patch["permissions.ask"] = draft.ask.length ? draft.ask : null;
  }
  if (!sameList(saved.deny, draft.deny)) {
    patch["permissions.deny"] = draft.deny.length ? draft.deny : null;
  }
  if (
    saved.usageIndicatorsSet !== draft.usageIndicatorsSet ||
    !sameList(saved.usageIndicators, draft.usageIndicators)
  ) {
    patch.usageIndicators = draft.usageIndicatorsSet ? draft.usageIndicators : null;
  }
  return patch;
}

function TriBoolSelect({
  label,
  hint,
  value,
  defaultLabel,
  onChange,
}: {
  label: string;
  hint: string;
  value: TriBool;
  defaultLabel: string;
  onChange: (v: TriBool) => void;
}) {
  return (
    <div className="flex items-center justify-between gap-3 rounded-lg border border-gray-100 px-3.5 py-2.5 dark:border-white/[0.06]">
      <div className="min-w-0">
        <div className="text-xs font-medium text-gray-900 dark:text-gray-100">{label}</div>
        <div className="mt-0.5 text-[11px] text-gray-400">{hint}</div>
      </div>
      <div className="inline-flex shrink-0 rounded-lg bg-gray-100 p-0.5 text-[11px] font-medium dark:bg-white/[0.06]">
        {(
          [
            { id: "" as const, text: defaultLabel },
            { id: "true" as const, text: "开" },
            { id: "false" as const, text: "关" },
          ] as const
        ).map((opt) => (
          <button
            key={opt.id || "default"}
            type="button"
            onClick={() => onChange(opt.id)}
            className={`rounded-md px-2 py-1 transition ${
              value === opt.id
                ? "bg-white text-gray-900 shadow-2xs dark:bg-zinc-200 dark:text-zinc-900"
                : "text-gray-500 hover:text-gray-800 dark:text-gray-400 dark:hover:text-gray-200"
            }`}
          >
            {opt.text}
          </button>
        ))}
      </div>
    </div>
  );
}

function SchemeSelect({
  value,
  schemes,
  excludeAdaptive,
  onChange,
}: {
  value: string;
  schemes: string[];
  excludeAdaptive?: boolean;
  onChange: (next: string) => void;
}) {
  const list = excludeAdaptive ? schemes.filter((s) => s !== "adaptive") : schemes;
  const known = value === "" || list.includes(value);
  return (
    <select className={inputCls} value={value} onChange={(e) => onChange(e.target.value)}>
      <option value="">（默认）</option>
      {!known && <option value={value}>{value}（自定义）</option>}
      {list.map((s) => (
        <option key={s} value={s}>
          {SCHEME_SWATCHES[s]?.label ?? `${s}（自定义主题）`}
        </option>
      ))}
    </select>
  );
}

export type SettingsSectionId = SectionId;

interface SettingsPanelProps {
  initialSection?: SectionId | null;
  onConsumedInitialSection?: () => void;
}

export function SettingsPanel({
  initialSection,
  onConsumedInitialSection,
}: SettingsPanelProps = {}) {
  const [section, setSection] = useState<SectionId>(initialSection ?? "models");

  useEffect(() => {
    if (initialSection) {
      setSection(initialSection);
      onConsumedInitialSection?.();
    }
  }, [initialSection, onConsumedInitialSection]);
  const [saved, setSaved] = useState<SettingsDraft | null>(null);
  const [draft, setDraft] = useState<SettingsDraft | null>(null);
  const [loadingSettings, setLoadingSettings] = useState(true);
  const [options, setOptions] = useState<AgySettingsOptions>({
    models: [],
    color_schemes: Object.keys(SCHEME_SWATCHES),
    custom_themes: [],
  });
  const [trusted, setTrusted] = useState(0);
  const [env, setEnv] = useState<AgyEnvVar[]>([]);
  const [shell, setShell] = useState<AgyShellHook[]>([]);
  const [compactAnalysis, setCompactAnalysis] = useState<CompactAnalysis | null>(null);
  const [compactLoading, setCompactLoading] = useState(false);
  const [backupKey, setBackupKey] = useState(0);
  const [savingSettings, setSavingSettings] = useState(false);
  const [flash, setFlash] = useState<FlashState | null>(null);
  const flashTimerRef = useRef<number | null>(null);

  const showFlash = useCallback((next: FlashState | null) => {
    if (flashTimerRef.current !== null) {
      window.clearTimeout(flashTimerRef.current);
      flashTimerRef.current = null;
    }
    setFlash(next);
    if (next) {
      pushToast(next.kind === "ok" ? "ok" : "error", next.text);
    }
    if (next?.kind === "ok") {
      flashTimerRef.current = window.setTimeout(() => {
        setFlash(null);
        flashTimerRef.current = null;
      }, FLASH_AUTO_DISMISS_MS);
    }
  }, []);

  useEffect(
    () => () => {
      if (flashTimerRef.current !== null) window.clearTimeout(flashTimerRef.current);
    },
    []
  );

  const loadSettings = useCallback(() => {
    setLoadingSettings(true);
    api
      .agySettings()
      .then((res) => {
        const d = toDraft(res);
        setSaved(d);
        setDraft(d);
        setTrusted(res.trusted_workspace_count);
        if (res.options) setOptions(res.options);
      })
      .catch((e) => showFlash({ kind: "error", text: errMsg(e) }))
      .finally(() => setLoadingSettings(false));
  }, [showFlash]);

  const loadCompactAnalysis = useCallback(() => {
    setCompactLoading(true);
    api
      .agyCompactAnalysis()
      .then(setCompactAnalysis)
      .catch((e) => showFlash({ kind: "error", text: errMsg(e) }))
      .finally(() => setCompactLoading(false));
  }, [showFlash]);

  useEffect(() => {
    loadSettings();
    api.agyEnv().then(setEnv).catch((e) => showFlash({ kind: "error", text: errMsg(e) }));
    api.agyShell().then(setShell).catch((e) => showFlash({ kind: "error", text: errMsg(e) }));
    loadCompactAnalysis();
  }, [loadSettings, loadCompactAnalysis, showFlash]);

  const patch = useMemo(() => (saved && draft ? buildPatch(saved, draft) : {}), [saved, draft]);
  const patchKeys = useMemo(() => Object.keys(patch), [patch]);
  const changeCount = patchKeys.length;

  const sectionChanges = useMemo(() => {
    const counts: Record<SectionId, number> = {
      models: 0,
      safety: 0,
      appearance: 0,
      editor: 0,
      env: 0,
      warmup: 0,
    };
    for (const key of patchKeys) {
      const sec = PATCH_KEY_SECTION[key];
      if (sec) counts[sec] += 1;
    }
    return counts;
  }, [patchKeys]);

  const saveSettings = useCallback(async () => {
    if (changeCount === 0 || savingSettings) return;
    setSavingSettings(true);
    try {
      const res = await api.agyPatchSettings(patch);
      const d = toDraft(res);
      setSaved(d);
      setDraft(d);
      if (res.options) setOptions(res.options);
      setBackupKey((k) => k + 1);
      showFlash({ kind: "ok", text: "已保存设置，新启动的 agy 会话生效（运行中的会话不会热读）。" });
    } catch (e) {
      showFlash({ kind: "error", text: errMsg(e) });
    } finally {
      setSavingSettings(false);
    }
  }, [changeCount, savingSettings, patch, showFlash]);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "s") {
        if (section !== "env" && changeCount > 0) {
          e.preventDefault();
          void saveSettings();
        }
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [section, changeCount, saveSettings]);

  const compact = env.find((v) => v.name === COMPACT_VAR);
  const set = <K extends keyof SettingsDraft>(field: K, value: SettingsDraft[K]) =>
    setDraft((d) => (d ? { ...d, [field]: value } : d));

  const toggleUsageIndicator = (id: string) => {
    if (!draft) return;
    const base = draft.usageIndicatorsSet
      ? draft.usageIndicators
      : ["context", "quota", "reset"];
    const next = base.includes(id) ? base.filter((x) => x !== id) : [...base, id];
    setDraft({ ...draft, usageIndicatorsSet: true, usageIndicators: next });
  };

  return (
    <div className="space-y-5">
      <div className="grid grid-cols-2 gap-3 lg:grid-cols-4">
        <StatTile
          label="默认模型"
          value={saved?.model || "默认"}
          active={section === "models"}
          dirty={sectionChanges.models > 0}
          onClick={() => setSection("models")}
        />
        <StatTile
          label="规划 / 执行模型"
          value={
            saved?.planner || saved?.executor
              ? `${saved.planner || "默认"} / ${saved.executor || "默认"}`
              : "默认"
          }
          active={section === "models"}
          dirty={sectionChanges.models > 0}
          onClick={() => setSection("models")}
        />
        <StatTile
          label="执行模式 / 权限"
          value={`${saved?.agentMode || "默认"} · ${saved?.toolPermission || "默认"}`}
          active={section === "safety"}
          dirty={sectionChanges.safety > 0}
          onClick={() => setSection("safety")}
        />
        <StatTile
          label="配色 / 自动压缩"
          value={`${saved?.colorScheme || "默认"} · ${compact?.value ?? "默认"}`}
          active={section === "appearance" || section === "env"}
          dirty={sectionChanges.appearance > 0}
          onClick={() => setSection(section === "appearance" ? "env" : "appearance")}
        />
      </div>

      <div className="flex flex-wrap items-center gap-1 border-b border-gray-200 pb-2 dark:border-white/[0.08]">
        {SECTIONS.map((s) => {
          const count = sectionChanges[s.id];
          return (
            <button
              key={s.id}
              type="button"
              onClick={() => setSection(s.id)}
              className={`inline-flex items-center gap-1.5 rounded-lg px-3 py-1.5 text-xs font-medium transition ${
                section === s.id
                  ? "bg-zinc-900 text-white dark:bg-zinc-100 dark:text-zinc-900"
                  : "text-gray-600 hover:bg-gray-100 dark:text-gray-400 dark:hover:bg-white/[0.06]"
              }`}
            >
              <span>{s.label}</span>
              {count > 0 && (
                <span
                  className={`rounded-full px-1.5 py-0.2 font-mono text-[10px] font-semibold ${
                    section === s.id
                      ? "bg-amber-400 text-zinc-900"
                      : "bg-amber-500/15 text-amber-700 dark:text-amber-300"
                  }`}
                >
                  {count}
                </span>
              )}
            </button>
          );
        })}
      </div>

      {flash && section !== "env" && (
        <div
          role="status"
          className={`flex items-center justify-between gap-3 rounded-xl border px-4 py-2.5 text-sm ${
            flash.kind === "ok"
              ? "border-emerald-500/25 bg-emerald-50 text-emerald-700 dark:bg-emerald-500/15 dark:text-emerald-300"
              : "border-red-500/25 bg-red-50 text-red-700 dark:bg-red-500/15 dark:text-red-300"
          }`}
        >
          <span>{flash.text}</span>
          <button
            type="button"
            aria-label="关闭提示"
            onClick={() => showFlash(null)}
            className="rounded-md p-0.5 opacity-70 transition hover:opacity-100"
          >
            <X className="h-4 w-4" />
          </button>
        </div>
      )}

      {section === "env" && changeCount > 0 && (
        <div className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-amber-500/30 bg-amber-50 px-4 py-2.5 text-xs text-amber-800 dark:bg-amber-500/10 dark:text-amber-300">
          <span>settings.json 中还有 {changeCount} 项未保存修改（环境变量区为即时保存，互不影响）。</span>
          <div className="flex items-center gap-2">
            <button
              type="button"
              className={ghostBtn}
              disabled={savingSettings}
              onClick={() => setDraft(saved)}
            >
              放弃设置修改
            </button>
            <button
              type="button"
              className={primaryBtn}
              disabled={savingSettings}
              onClick={() => void saveSettings()}
            >
              {savingSettings ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Save className="h-3.5 w-3.5" />}
              立即保存设置
            </button>
          </div>
        </div>
      )}

      {loadingSettings && section !== "env" && (
        <div className="space-y-3" aria-busy="true">
          <div className="h-44 animate-pulse rounded-xl border border-gray-200/80 bg-gray-50/70 dark:border-white/[0.06] dark:bg-white/[0.02]" />
          <div className="h-24 animate-pulse rounded-xl border border-gray-200/80 bg-gray-50/70 dark:border-white/[0.06] dark:bg-white/[0.02]" />
        </div>
      )}

      {draft && section === "models" && (
        <SectionCard
          title="模型与编排器"
          desc="支持直接搜索预设模型或输入自定义模型名；点击输入框右侧清空按钮即恢复「跟随默认」（删除该键）。"
        >
          <div className="space-y-4">
            <div className="grid gap-4 md:grid-cols-2">
              <Field label="默认对话模型" hint="settings.json → model">
                <ModelCombobox
                  value={draft.model}
                  options={options.models}
                  placeholder="例如 Gemini Neon (High)"
                  onChange={(v) => set("model", v)}
                />
              </Field>
              <Field label="模型提供商" hint="modelProvider，通常保持默认即可">
                <select
                  className={inputCls}
                  value={draft.modelProvider}
                  onChange={(e) => set("modelProvider", e.target.value)}
                >
                  {MODEL_PROVIDERS.map((p) => (
                    <option key={p.value || "default"} value={p.value}>
                      {p.label}
                    </option>
                  ))}
                </select>
              </Field>
              <Field
                label="Orchestrator 规划模型"
                hint="orchestrator.planner · 仅在启用 Orchestrator 模式时生效，负责任务拆解与架构规划"
              >
                <ModelCombobox
                  value={draft.planner}
                  options={options.models}
                  placeholder="例如 Gemini Neon (High)"
                  excludeOrchestrator
                  onChange={(v) => set("planner", v)}
                />
              </Field>
              <Field
                label="Orchestrator 执行模型"
                hint="orchestrator.executor · 仅在启用 Orchestrator 模式时生效，负责具体代码修改与执行"
              >
                <ModelCombobox
                  value={draft.executor}
                  options={options.models}
                  placeholder="例如 Gemini Carbon (Medium)"
                  excludeOrchestrator
                  onChange={(v) => set("executor", v)}
                />
              </Field>
            </div>
            <TriBoolSelect
              label="使用 Google One AI Credits"
              hint="useG1Credits · 超出常规额度时自动使用 AI Credits"
              value={draft.useG1Credits}
              defaultLabel="默认"
              onChange={(v) => set("useG1Credits", v)}
            />
          </div>
        </SectionCard>
      )}

      {draft && section === "safety" && (
        <SectionCard
          title="执行模式、权限与安全"
          desc={`命令规则支持通配符（如 command(git *)、command(*)）。已受信任工作区 ${trusted} 个（请在「高级 JSON」中管理）。`}
        >
          <div className="space-y-4">
            <div className="grid gap-4 md:grid-cols-2">
              <Field label="Agent 执行模式" hint="agentMode">
                <select
                  className={inputCls}
                  value={draft.agentMode}
                  onChange={(e) => set("agentMode", e.target.value)}
                >
                  {AGENT_MODES.map((m) => (
                    <option key={m.value || "default"} value={m.value}>
                      {m.label}
                    </option>
                  ))}
                </select>
              </Field>
              <Field label="工具权限策略" hint="toolPermission">
                <select
                  className={inputCls}
                  value={draft.toolPermission}
                  onChange={(e) => set("toolPermission", e.target.value)}
                >
                  {!TOOL_PERMISSIONS.some((p) => p.value === draft.toolPermission) && (
                    <option value={draft.toolPermission}>{draft.toolPermission}（自定义）</option>
                  )}
                  {TOOL_PERMISSIONS.map((p) => (
                    <option key={p.value || "default"} value={p.value}>
                      {p.label}
                    </option>
                  ))}
                </select>
              </Field>
              <Field label="产物审阅策略" hint="artifactReviewPolicy">
                <select
                  className={inputCls}
                  value={draft.artifactReviewPolicy}
                  onChange={(e) => set("artifactReviewPolicy", e.target.value)}
                >
                  {ARTIFACT_REVIEW_POLICIES.map((p) => (
                    <option key={p.value || "default"} value={p.value}>
                      {p.label}
                    </option>
                  ))}
                </select>
              </Field>
            </div>

            <div className="grid gap-3 md:grid-cols-2">
              <TriBoolSelect
                label="启用终端沙箱"
                hint="enableTerminalSandbox · 隔离命令文件系统与网络权限"
                value={draft.enableTerminalSandbox}
                defaultLabel="默认"
                onChange={(v) => set("enableTerminalSandbox", v)}
              />
              <TriBoolSelect
                label="允许访问工作区之外的文件"
                hint="allowNonWorkspaceAccess · 关闭时仅限当前项目目录"
                value={draft.allowNonWorkspaceAccess}
                defaultLabel="默认"
                onChange={(v) => set("allowNonWorkspaceAccess", v)}
              />
            </div>

            <div className="grid gap-4 lg:grid-cols-3">
              <ChipList
                label="自动允许（permissions.allow）"
                items={draft.allow}
                placeholder="如 command(git *)"
                tone="green"
                onChange={(v) => set("allow", v)}
              />
              <ChipList
                label="每次确认（permissions.ask）"
                items={draft.ask}
                placeholder="如 command(rm *)"
                tone="amber"
                onChange={(v) => set("ask", v)}
              />
              <ChipList
                label="禁止执行（permissions.deny）"
                items={draft.deny}
                placeholder="如 command(sudo *)"
                tone="red"
                onChange={(v) => set("deny", v)}
              />
            </div>
          </div>
        </SectionCard>
      )}

      {draft && section === "appearance" && (
        <SectionCard
          title="配色方案、界面与通知"
          desc={
            options.custom_themes.length > 0
              ? `已自动识别 ${options.custom_themes.length} 个本地自定义主题（~/.gemini/antigravity-cli/themes/）。`
              : "支持官方 9 套配色及 ~/.gemini/antigravity-cli/themes/ 下的自定义主题。"
          }
        >
          <div className="space-y-4">
            <div className="grid grid-cols-2 gap-2 sm:grid-cols-3 lg:grid-cols-5">
              <button
                type="button"
                onClick={() => set("colorScheme", "")}
                className={`flex items-center gap-2 rounded-lg border px-2.5 py-2 text-left text-xs transition ${
                  draft.colorScheme === ""
                    ? "border-zinc-900 bg-zinc-50 font-semibold text-zinc-900 ring-1 ring-zinc-900/20 dark:border-zinc-200 dark:bg-white/[0.08] dark:text-white"
                    : "border-gray-200 text-gray-700 hover:bg-gray-50 dark:border-white/10 dark:text-gray-300 dark:hover:bg-white/[0.04]"
                }`}
              >
                <span className="flex h-4 w-4 shrink-0 items-center justify-center rounded border border-dashed border-gray-400 text-[9px] text-gray-400">
                  A
                </span>
                <span className="truncate">跟随默认</span>
              </button>
              {options.color_schemes.map((scheme) => {
                const swatch = SCHEME_SWATCHES[scheme];
                const active = draft.colorScheme === scheme;
                return (
                  <button
                    key={scheme}
                    type="button"
                    onClick={() => set("colorScheme", active ? "" : scheme)}
                    className={`flex items-center gap-2 rounded-lg border px-2.5 py-2 text-left text-xs transition ${
                      active
                        ? "border-zinc-900 bg-zinc-50 font-semibold text-zinc-900 ring-1 ring-zinc-900/20 dark:border-zinc-200 dark:bg-white/[0.08] dark:text-white"
                        : "border-gray-200 text-gray-700 hover:bg-gray-50 dark:border-white/10 dark:text-gray-300 dark:hover:bg-white/[0.04]"
                    }`}
                  >
                    <span
                      className="flex h-4 w-4 shrink-0 items-center justify-center rounded border border-black/15"
                      style={{ backgroundColor: swatch?.bg ?? "#1e1f24" }}
                    >
                      <span
                        className="h-1.5 w-1.5 rounded-full"
                        style={{ backgroundColor: swatch?.accent ?? "#a1a1aa" }}
                      />
                    </span>
                    <span className="truncate">{scheme}</span>
                  </button>
                );
              })}
            </div>

            {draft.colorScheme === "adaptive" && (
              <div className="grid gap-4 rounded-lg border border-gray-200 bg-gray-50/70 p-3.5 md:grid-cols-2 dark:border-white/10 dark:bg-white/[0.02]">
                <Field label="浅色终端配色" hint="lightColorScheme">
                  <SchemeSelect
                    value={draft.lightColorScheme}
                    schemes={options.color_schemes}
                    excludeAdaptive
                    onChange={(v) => set("lightColorScheme", v)}
                  />
                </Field>
                <Field label="深色终端配色" hint="darkColorScheme">
                  <SchemeSelect
                    value={draft.darkColorScheme}
                    schemes={options.color_schemes}
                    excludeAdaptive
                    onChange={(v) => set("darkColorScheme", v)}
                  />
                </Field>
              </div>
            )}

            <div className="grid gap-4 md:grid-cols-2">
              <Field label="运行指示灯速度" hint="runningLightSpeed">
                <select
                  className={inputCls}
                  value={draft.runningLightSpeed}
                  onChange={(e) => set("runningLightSpeed", e.target.value)}
                >
                  {RUNNING_LIGHT_SPEEDS.map((r) => (
                    <option key={r.value || "default"} value={r.value}>
                      {r.label}
                    </option>
                  ))}
                </select>
              </Field>
              <Field label="备用屏幕模式" hint="altScreenMode">
                <select
                  className={inputCls}
                  value={draft.altScreenMode}
                  onChange={(e) => set("altScreenMode", e.target.value)}
                >
                  {ALT_SCREEN_MODES.map((m) => (
                    <option key={m.value || "default"} value={m.value}>
                      {m.label}
                    </option>
                  ))}
                </select>
              </Field>
            </div>

            <div className="rounded-lg border border-gray-100 p-3.5 dark:border-white/[0.06]">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex flex-wrap items-center gap-2">
                  <div>
                    <div className="flex items-center gap-2 text-xs font-medium">
                      <span>底部用量指示器（usageIndicators）</span>
                      <Badge tone={draft.usageIndicatorsSet ? "blue" : "gray"}>
                        {draft.usageIndicatorsSet ? "已自定义" : "系统默认"}
                      </Badge>
                    </div>
                    <div className="text-[11px] text-gray-400">
                      控制 agy 内置底部栏展示哪些指标
                    </div>
                  </div>
                </div>
                {draft.usageIndicatorsSet && (
                  <button
                    type="button"
                    className="text-[11px] text-gray-500 hover:underline dark:text-gray-400"
                    onClick={() =>
                      setDraft({ ...draft, usageIndicatorsSet: false, usageIndicators: [] })
                    }
                  >
                    恢复默认
                  </button>
                )}
              </div>
              <div className="mt-2.5 flex flex-wrap gap-2">
                {USAGE_INDICATOR_ITEMS.map((item) => {
                  const active = draft.usageIndicatorsSet
                    ? draft.usageIndicators.includes(item.id)
                    : true;
                  return (
                    <button
                      key={item.id}
                      type="button"
                      onClick={() => toggleUsageIndicator(item.id)}
                      className={`rounded-md border px-2.5 py-1 text-xs font-medium transition ${
                        active
                          ? "border-zinc-900 bg-zinc-900 text-white dark:border-zinc-200 dark:bg-zinc-200 dark:text-zinc-900"
                          : "border-gray-200 text-gray-500 hover:bg-gray-50 dark:border-white/10 dark:text-gray-400"
                      }`}
                    >
                      {item.label}
                    </button>
                  );
                })}
              </div>
            </div>

            <div className="grid gap-3 md:grid-cols-2">
              <TriBoolSelect
                label="显示思考过程"
                hint="showThinking"
                value={draft.showThinking}
                defaultLabel="默认"
                onChange={(v) => set("showThinking", v)}
              />
              <TriBoolSelect
                label="隐藏活跃项面板"
                hint="hideActiveItems"
                value={draft.hideActiveItems}
                defaultLabel="默认"
                onChange={(v) => set("hideActiveItems", v)}
              />
              <TriBoolSelect
                label="桌面通知"
                hint="notifications · 任务完成或等待确认时提醒"
                value={draft.notifications}
                defaultLabel="默认"
                onChange={(v) => set("notifications", v)}
              />
              <TriBoolSelect
                label="显示使用提示"
                hint="showTips"
                value={draft.showTips}
                defaultLabel="默认"
                onChange={(v) => set("showTips", v)}
              />
              <TriBoolSelect
                label="显示反馈调查"
                hint="showFeedbackSurvey"
                value={draft.showFeedbackSurvey}
                defaultLabel="默认"
                onChange={(v) => set("showFeedbackSurvey", v)}
              />
            </div>
          </div>
        </SectionCard>
      )}

      {draft && section === "editor" && (
        <SectionCard title="编辑器、输入与会话行为" desc="配置外部编辑器、Vim 键位、排队消息、历史长度与共享服务。">
          <div className="space-y-4">
            <div className="grid gap-4 md:grid-cols-3">
              <Field label="外部编辑器命令" hint="editor，如 code --wait / nvim">
                <input
                  className={inputCls}
                  value={draft.editor}
                  placeholder="默认读取 $VISUAL / $EDITOR"
                  onChange={(e) => set("editor", e.target.value)}
                />
              </Field>
              <Field label="输入编辑模式" hint="editorMode">
                <select
                  className={inputCls}
                  value={draft.editorMode}
                  onChange={(e) => set("editorMode", e.target.value)}
                >
                  {EDITOR_MODES.map((m) => (
                    <option key={m.value || "default"} value={m.value}>
                      {m.label}
                    </option>
                  ))}
                </select>
              </Field>
              <Field label="输入历史条数" hint="historySize（10–100000，默认 2000）">
                <input
                  type="number"
                  min={10}
                  max={100000}
                  className={`${inputCls} font-mono`}
                  value={draft.historySize}
                  placeholder="2000"
                  onChange={(e) => set("historySize", e.target.value)}
                />
              </Field>
              <Field label="运行中发送消息行为" hint="queuedMessages">
                <select
                  className={inputCls}
                  value={draft.queuedMessages}
                  onChange={(e) => set("queuedMessages", e.target.value)}
                >
                  {QUEUED_MESSAGE_MODES.map((m) => (
                    <option key={m.value || "default"} value={m.value}>
                      {m.label}
                    </option>
                  ))}
                </select>
              </Field>
              <Field label="选择器分组方式" hint="pickerGrouping">
                <select
                  className={inputCls}
                  value={draft.pickerGrouping}
                  onChange={(e) => set("pickerGrouping", e.target.value)}
                >
                  {PICKER_GROUPINGS.map((m) => (
                    <option key={m.value || "default"} value={m.value}>
                      {m.label}
                    </option>
                  ))}
                </select>
              </Field>
              <Field label="共享后台服务模式" hint="sharedServer">
                <select
                  className={inputCls}
                  value={draft.sharedServer}
                  onChange={(e) => set("sharedServer", e.target.value)}
                >
                  {SHARED_SERVER_MODES.map((m) => (
                    <option key={m.value || "default"} value={m.value}>
                      {m.label}
                    </option>
                  ))}
                </select>
              </Field>
            </div>

            <div className="grid gap-3 md:grid-cols-2">
              <TriBoolSelect
                label="Vim 默认进入插入模式"
                hint="vimInsertFirst"
                value={draft.vimInsertFirst}
                defaultLabel="默认"
                onChange={(v) => set("vimInsertFirst", v)}
              />
              <TriBoolSelect
                label="选中文本自动复制"
                hint="copyOnSelect"
                value={draft.copyOnSelect}
                defaultLabel="默认"
                onChange={(v) => set("copyOnSelect", v)}
              />
              <TriBoolSelect
                label="使用终端原生光标"
                hint="useTerminalCursor"
                value={draft.useTerminalCursor}
                defaultLabel="默认"
                onChange={(v) => set("useTerminalCursor", v)}
              />
              <TriBoolSelect
                label="启动时打开 Agent 视图"
                hint="agentViewOnStart"
                value={draft.agentViewOnStart}
                defaultLabel="默认"
                onChange={(v) => set("agentViewOnStart", v)}
              />
              <TriBoolSelect
                label="窗口缩放时清空滚动缓冲"
                hint="clearScrollbackOnResize"
                value={draft.clearScrollbackOnResize}
                defaultLabel="默认"
                onChange={(v) => set("clearScrollbackOnResize", v)}
              />
              <TriBoolSelect
                label="禁用斜杠命令"
                hint="disableSlashCommands"
                value={draft.disableSlashCommands}
                defaultLabel="默认"
                onChange={(v) => set("disableSlashCommands", v)}
              />
            </div>
          </div>
        </SectionCard>
      )}

      {draft && section !== "env" && section !== "warmup" && (
        <>
          <div className="sticky bottom-3 z-10 flex flex-wrap items-center justify-between gap-3 rounded-xl border border-gray-200 bg-[var(--bg-elevated)]/95 px-4 py-3 shadow-md backdrop-blur dark:border-white/10 dark:bg-[#141519]/95">
            <div className="flex flex-wrap items-center gap-2 text-xs text-gray-600 dark:text-gray-300">
              <span className={changeCount > 0 ? "font-medium text-amber-700 dark:text-amber-300" : ""}>
                {changeCount > 0 ? `有 ${changeCount} 项未保存修改` : "没有未保存的修改"}
              </span>
              {changeCount > 0 && (
                <span className="truncate font-mono text-[11px] text-gray-400" title={patchKeys.join(", ")}>
                  ({patchKeys.slice(0, 3).join(", ")}
                  {patchKeys.length > 3 ? ` 等 ${patchKeys.length} 项` : ""})
                </span>
              )}
              <span className="text-gray-400">· 保存后仅对新启动会话生效</span>
            </div>
            <div className="flex gap-2">
              <button
                type="button"
                className={ghostBtn}
                disabled={changeCount === 0 || savingSettings}
                onClick={() => setDraft(saved)}
              >
                放弃修改
              </button>
              <button
                type="button"
                className={primaryBtn}
                disabled={changeCount === 0 || savingSettings}
                title="快捷键 Ctrl/⌘ + S"
                onClick={() => void saveSettings()}
              >
                {savingSettings ? <Loader2 className="h-4 w-4 animate-spin" /> : <Save className="h-4 w-4" />}
                {savingSettings ? "保存中..." : "保存设置"}
              </button>
            </div>
          </div>
          <BackupsList kind="settings" refreshKey={backupKey} onRestored={loadSettings} />
        </>
      )}

      {section === "env" && (
        <EnvSection
          env={env}
          shell={shell}
          compactAnalysis={compactAnalysis}
          compactLoading={compactLoading}
          onEnvChange={setEnv}
          onShellChange={setShell}
          onCompactAnalysisChange={setCompactAnalysis}
          onRefreshCompactAnalysis={loadCompactAnalysis}
        />
      )}

      {section === "warmup" && <WarmupSchedulePanel />}
    </div>
  );
}
