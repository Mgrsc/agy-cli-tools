import { useCallback, useEffect, useRef, useState } from "react";
import { Loader2, Plus, Save, Trash2, X } from "lucide-react";
import { AgyEnvVar, AgyShellHook, CompactAnalysis, api } from "../../api";
import { CompactAdvisorCard } from "./CompactAdvisorCard";
import { pushToast } from "../../lib/toast";
import { SectionCard, dangerBtn, errMsg, ghostBtn, inputCls, primaryBtn } from "./shared";

export const COMPACT_VAR = "AGY_CLI_AUTO_COMPACT_OVERRIDE";
const COMPACT_PRESETS = ["150K", "200K", "250K", "300K", "400K"];
const CUSTOM_NAME_PATTERN = /^AGY_[A-Z0-9_]+$/;
const FLASH_AUTO_DISMISS_MS = 4000;

const ENV_LABELS: Record<string, { label: string; hint: string }> = {
  AGY_CLI_MODEL_API_MAX_RETRIES: { label: "模型 API 最大重试次数", hint: "0–20 的整数" },
  AGY_CLI_BACKGROUND_TASK_IDLE_NUDGE_SECONDS: {
    label: "后台任务空闲提醒间隔（秒）",
    hint: "0–86400 的整数",
  },
  AGY_CLI_DISABLE_AUTO_UPDATE: { label: "禁用 agy 自动更新", hint: "开启后写入 1" },
  AGY_CLI_GRAPHICS: { label: "终端图形协议覆盖", hint: "留空自动检测" },
  AGY_CLI_OSC94: { label: "OSC 9;4 进度条提示", hint: "留空自动检测" },
  AGY_CLI_MAC_OPTION_AS_ALT: { label: "macOS Option 键作为 Alt", hint: "开启后写入 1" },
};

const ENV_ENUM_OPTIONS: Record<string, Array<{ value: string; label: string }>> = {
  AGY_CLI_GRAPHICS: [
    { value: "", label: "自动" },
    { value: "off", label: "off（关闭）" },
    { value: "kitty", label: "kitty" },
    { value: "iterm2", label: "iterm2" },
    { value: "sixel", label: "sixel" },
  ],
  AGY_CLI_OSC94: [
    { value: "", label: "自动" },
    { value: "1", label: "1（强制开启）" },
    { value: "0", label: "0（关闭）" },
  ],
};

interface FlashState {
  kind: "ok" | "error";
  text: string;
}

interface EnvSectionProps {
  env: AgyEnvVar[];
  shell: AgyShellHook[];
  compactAnalysis: CompactAnalysis | null;
  compactLoading: boolean;
  onEnvChange: (vars: AgyEnvVar[]) => void;
  onShellChange: (hooks: AgyShellHook[]) => void;
  onCompactAnalysisChange: (next: CompactAnalysis | null) => void;
  onRefreshCompactAnalysis: () => void;
}

export function EnvSection({
  env,
  shell,
  compactAnalysis,
  compactLoading,
  onEnvChange,
  onShellChange,
  onCompactAnalysisChange,
  onRefreshCompactAnalysis,
}: EnvSectionProps) {
  const [envDraft, setEnvDraft] = useState<Record<string, string>>({});
  const [customName, setCustomName] = useState("");
  const [customValue, setCustomValue] = useState("");
  const [deleteTarget, setDeleteTarget] = useState<string | null>(null);
  const [pendingKeys, setPendingKeys] = useState<Record<string, boolean>>({});
  const [flash, setFlash] = useState<FlashState | null>(null);
  const flashTimerRef = useRef<number | null>(null);

  useEffect(() => {
    setEnvDraft(Object.fromEntries(env.map((v) => [v.name, v.value ?? ""])));
  }, [env]);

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

  useEffect(() => {
    if (!deleteTarget) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !pendingKeys[`delete:${deleteTarget}`]) setDeleteTarget(null);
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [deleteTarget, pendingKeys]);

  const setPending = (key: string, active: boolean) => {
    setPendingKeys((prev) => {
      if (active) return { ...prev, [key]: true };
      const { [key]: _removed, ...rest } = prev;
      return rest;
    });
  };

  const saveEnv = async (key: string, body: Record<string, string | null>, message: string) => {
    setPending(key, true);
    try {
      onEnvChange(await api.agyPutEnv(body));
      if (COMPACT_VAR in body) {
        onRefreshCompactAnalysis();
      }
      showFlash({ kind: "ok", text: message });
    } catch (e) {
      showFlash({ kind: "error", text: errMsg(e) });
    } finally {
      setPending(key, false);
    }
  };

  const saveVar = (name: string, nextValue?: string) => {
    const raw = nextValue !== undefined ? nextValue : (envDraft[name] ?? "");
    return saveEnv(
      `var:${name}`,
      { [name]: raw.trim() || null },
      `已保存 ${name}，新启动的 agy 会话生效（需已接入 shell）。`
    );
  };

  const applyCompactStrategy = async (strategy: string) => {
    setPending("compact-advisor", true);
    try {
      const next = await api.agyCompactApply(strategy);
      onCompactAnalysisChange(next);
      onEnvChange(await api.agyEnv());
      showFlash({
        kind: "ok",
        text: `已应用推荐阈值 ${next.current_override ?? ""}，下次运行 agy 时自动生效。`,
      });
    } catch (e) {
      showFlash({ kind: "error", text: errMsg(e) });
    } finally {
      setPending("compact-advisor", false);
    }
  };

  const updateCompactAutoTune = async (enabled: boolean, strategy?: string) => {
    setPending("compact-advisor", true);
    try {
      const next = await api.agyCompactAutoTune(enabled, strategy);
      onCompactAnalysisChange(next);
      onEnvChange(await api.agyEnv());
      showFlash({ kind: "ok", text: enabled ? "已更新每日自动微调配置。" : "已关闭每日自动微调。" });
    } catch (e) {
      showFlash({ kind: "error", text: errMsg(e) });
    } finally {
      setPending("compact-advisor", false);
    }
  };

  const addCustom = async () => {
    const name = customName.trim();
    if (!CUSTOM_NAME_PATTERN.test(name)) {
      showFlash({ kind: "error", text: "自定义变量名必须以 AGY_ 开头，只含大写字母、数字和下划线" });
      return;
    }
    await saveEnv("custom-add", { [name]: customValue.trim() || null }, `已保存 ${name}`);
    setCustomName("");
    setCustomValue("");
  };

  const confirmDeleteCustom = async () => {
    if (!deleteTarget) return;
    const name = deleteTarget;
    setPending(`delete:${name}`, true);
    try {
      onEnvChange(await api.agyPutEnv({ [name]: null }));
      setDeleteTarget(null);
      showFlash({ kind: "ok", text: `已删除 ${name}` });
    } catch (e) {
      showFlash({ kind: "error", text: errMsg(e) });
    } finally {
      setPending(`delete:${name}`, false);
    }
  };

  const toggleShell = async (install: boolean) => {
    setPending("shell", true);
    try {
      onShellChange(await api.agySetShell(install));
      showFlash({
        kind: "ok",
        text: install
          ? "已接入 shell（含 agy 启动前环境变量刷新），新开终端或执行 source 后生效。"
          : "已移除 shell 接入",
      });
    } catch (e) {
      showFlash({ kind: "error", text: errMsg(e) });
    } finally {
      setPending("shell", false);
    }
  };

  const shellReady = shell.some((s) => s.installed);
  const shellNeedsUpgrade = shell.some((s) => s.exists && s.installed && !s.has_wrapper);
  const compact = env.find((v) => v.name === COMPACT_VAR);
  const compactDraft = envDraft[COMPACT_VAR] ?? "";
  const knownOthers = env.filter((v) => v.name !== COMPACT_VAR && !v.custom);
  const customs = env.filter((v) => v.custom);
  const compactSaving = Boolean(pendingKeys[`var:${COMPACT_VAR}`]);
  const advisorBusy = Boolean(pendingKeys["compact-advisor"]);
  const shellBusy = Boolean(pendingKeys.shell);

  return (
    <div className="space-y-5">
      {flash && (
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

      <SectionCard
        title="自动压缩阈值"
        desc={
          <>
            环境变量 <span className="font-mono">{COMPACT_VAR}</span>。不设置则使用服务端默认（约 250K–260K，不会等到 1M 才压缩）；推荐结合下方实测拐点按需调整。
          </>
        }
      >
        <div className="flex flex-wrap items-center gap-2">
          {COMPACT_PRESETS.map((p) => {
            const active = compactDraft.trim().toUpperCase() === p;
            return (
              <button
                key={p}
                type="button"
                onClick={() => setEnvDraft((d) => ({ ...d, [COMPACT_VAR]: p }))}
                className={`inline-flex h-9 items-center rounded-lg border px-3 font-mono text-xs font-medium transition ${
                  active
                    ? "border-zinc-900 bg-zinc-900 text-white dark:border-zinc-100 dark:bg-zinc-100 dark:text-zinc-900"
                    : "border-gray-200 bg-white text-gray-700 hover:bg-gray-50 dark:border-white/10 dark:bg-white/[0.04] dark:text-gray-200 dark:hover:bg-white/[0.08]"
                }`}
              >
                {p}
              </button>
            );
          })}
          <button
            type="button"
            onClick={() => setEnvDraft((d) => ({ ...d, [COMPACT_VAR]: "" }))}
            className={`inline-flex h-9 items-center rounded-lg border px-3 text-xs font-medium transition ${
              compactDraft.trim() === ""
                ? "border-zinc-900 bg-zinc-900 text-white dark:border-zinc-100 dark:bg-zinc-100 dark:text-zinc-900"
                : "border-gray-200 bg-white text-gray-700 hover:bg-gray-50 dark:border-white/10 dark:bg-white/[0.04] dark:text-gray-200 dark:hover:bg-white/[0.08]"
            }`}
          >
            服务端默认
          </button>
          <input
            aria-label="自动压缩阈值"
            className={`${inputCls} max-w-44 font-mono`}
            placeholder="如 250K / 300K / 25%"
            value={compactDraft}
            onChange={(e) => setEnvDraft((d) => ({ ...d, [COMPACT_VAR]: e.target.value }))}
          />
          <button
            type="button"
            className={primaryBtn}
            disabled={compactSaving || compactDraft === (compact?.value ?? "")}
            onClick={() => void saveVar(COMPACT_VAR)}
          >
            {compactSaving ? <Loader2 className="h-4 w-4 animate-spin" /> : <Save className="h-4 w-4" />}
            {compactSaving ? "保存中..." : "保存"}
          </button>
        </div>

        <CompactAdvisorCard
          analysis={compactAnalysis}
          loading={compactLoading}
          busy={advisorBusy}
          currentOverride={compact?.value ?? null}
          onRefresh={onRefreshCompactAnalysis}
          onApplyStrategy={applyCompactStrategy}
          onUpdateAutoTune={updateCompactAutoTune}
        />

        <div className="mt-4 space-y-2 border-t border-gray-100 pt-3 text-xs text-gray-500 dark:border-white/[0.06] dark:text-gray-400">
          <div>
            环境变量由 shell 接入写入 ~/.zshrc / ~/.bashrc（修改前自动备份）。新版接入包含 agy 启动前刷新包装器，修改阈值后无需重启终端，下次运行 agy 即可生效。
          </div>
          <div className="flex flex-wrap items-center gap-3">
            {shell.map((h) => (
              <span key={h.file} className="font-mono">
                {h.file}：
                {!h.exists
                  ? "不存在"
                  : !h.installed
                    ? "未接入"
                    : h.has_wrapper
                      ? "已接入（含启动前刷新）"
                      : "已接入（旧版，建议升级）"}
              </span>
            ))}
            {shellNeedsUpgrade && (
              <button
                type="button"
                className={primaryBtn}
                disabled={shellBusy}
                onClick={() => void toggleShell(true)}
              >
                {shellBusy && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
                升级 shell 接入
              </button>
            )}
            <button
              type="button"
              className={ghostBtn}
              disabled={shellBusy}
              onClick={() => void toggleShell(!shellReady)}
            >
              {shellReady ? "移除接入" : "一键接入 shell"}
            </button>
          </div>
        </div>
      </SectionCard>

      <SectionCard title="其他环境变量" desc="官方 CLI 环境变量与自定义 AGY_* 实验变量，通过 agy-tools env 导出。">
        <ul className="divide-y divide-gray-100 dark:divide-white/[0.06]">
          {knownOthers.map((v) => {
            const meta = ENV_LABELS[v.name];
            const current = envDraft[v.name] ?? "";
            const rowBusy = Boolean(pendingKeys[`var:${v.name}`]);
            const enumOpts = ENV_ENUM_OPTIONS[v.name];

            return (
              <li key={v.name} className="flex flex-wrap items-center justify-between gap-3 py-3">
                <div className="min-w-0">
                  <div className="text-sm font-medium text-gray-900 dark:text-gray-100">{meta?.label ?? v.name}</div>
                  <div className="font-mono text-[11px] text-gray-400">
                    {v.name} · {meta?.hint ?? v.description}
                  </div>
                </div>
                {v.kind === "flag" ? (
                  <button
                    type="button"
                    role="switch"
                    aria-checked={v.value === "1"}
                    aria-label={meta?.label ?? v.name}
                    disabled={rowBusy}
                    onClick={() =>
                      void saveEnv(
                        `var:${v.name}`,
                        { [v.name]: v.value === "1" ? null : "1" },
                        `已${v.value === "1" ? "关闭" : "开启"} ${v.name}`
                      )
                    }
                    className={`relative h-5 w-9 shrink-0 rounded-full transition disabled:opacity-50 ${
                      v.value === "1" ? "bg-emerald-500" : "bg-gray-300 dark:bg-white/20"
                    }`}
                  >
                    <span
                      className={`absolute top-0.5 h-4 w-4 rounded-full bg-white shadow transition-all ${
                        v.value === "1" ? "left-[18px]" : "left-0.5"
                      }`}
                    />
                  </button>
                ) : enumOpts ? (
                  <div className="flex items-center gap-2">
                    <select
                      aria-label={meta?.label ?? v.name}
                      className={`${inputCls} w-40 font-mono text-xs`}
                      value={current}
                      disabled={rowBusy}
                      onChange={(e) => {
                        const val = e.target.value;
                        setEnvDraft((d) => ({ ...d, [v.name]: val }));
                        void saveVar(v.name, val);
                      }}
                    >
                      {current !== "" && !enumOpts.some((o) => o.value === current) && (
                        <option value={current}>{current}（自定义）</option>
                      )}
                      {enumOpts.map((opt) => (
                        <option key={opt.value || "auto"} value={opt.value}>
                          {opt.label}
                        </option>
                      ))}
                    </select>
                    {rowBusy && <Loader2 className="h-3.5 w-3.5 animate-spin text-gray-400" />}
                  </div>
                ) : (
                  <div className="flex items-center gap-2">
                    <input
                      aria-label={meta?.label ?? v.name}
                      className={`${inputCls} w-32 text-right font-mono`}
                      placeholder="默认"
                      value={current}
                      disabled={rowBusy}
                      onChange={(e) => setEnvDraft((d) => ({ ...d, [v.name]: e.target.value }))}
                      onKeyDown={(e) => {
                        if (e.key === "Enter" && current !== (v.value ?? "")) {
                          void saveVar(v.name);
                        }
                      }}
                    />
                    <button
                      type="button"
                      className={ghostBtn}
                      disabled={rowBusy || current === (v.value ?? "")}
                      onClick={() => void saveVar(v.name)}
                    >
                      {rowBusy ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : "保存"}
                    </button>
                  </div>
                )}
              </li>
            );
          })}

          {customs.map((v) => {
            const rowBusy = Boolean(pendingKeys[`var:${v.name}`] || pendingKeys[`delete:${v.name}`]);
            const current = envDraft[v.name] ?? "";
            return (
              <li key={v.name} className="flex flex-wrap items-center justify-between gap-3 py-3">
                <div className="min-w-0">
                  <div className="font-mono text-sm font-medium text-gray-900 dark:text-gray-100">{v.name}</div>
                  <div className="font-mono text-[11px] text-gray-400">自定义环境变量</div>
                </div>
                <div className="flex items-center gap-2">
                  <input
                    aria-label={v.name}
                    className={`${inputCls} w-40 font-mono`}
                    value={current}
                    disabled={rowBusy}
                    onChange={(e) => setEnvDraft((d) => ({ ...d, [v.name]: e.target.value }))}
                  />
                  <button
                    type="button"
                    className={ghostBtn}
                    disabled={rowBusy || current === (v.value ?? "")}
                    onClick={() => void saveVar(v.name)}
                  >
                    保存
                  </button>
                  <button
                    type="button"
                    className={dangerBtn}
                    disabled={rowBusy}
                    onClick={() => setDeleteTarget(v.name)}
                    title="删除"
                  >
                    <Trash2 className="h-3.5 w-3.5" />
                  </button>
                </div>
              </li>
            );
          })}
        </ul>

        <div className="mt-4 flex flex-wrap items-center gap-2 border-t border-gray-100 pt-4 dark:border-white/[0.06]">
          <input
            aria-label="新变量名"
            className={`${inputCls} max-w-60 font-mono uppercase`}
            placeholder="AGY_..."
            value={customName}
            disabled={Boolean(pendingKeys["custom-add"])}
            onChange={(e) => setCustomName(e.target.value.toUpperCase())}
            onKeyDown={(e) => {
              if (e.key === "Enter" && customName.trim() && customValue.trim()) {
                e.preventDefault();
                void addCustom();
              }
            }}
          />
          <input
            aria-label="新变量值"
            className={`${inputCls} max-w-48 font-mono`}
            placeholder="值"
            value={customValue}
            disabled={Boolean(pendingKeys["custom-add"])}
            onChange={(e) => setCustomValue(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && customName.trim() && customValue.trim()) {
                e.preventDefault();
                void addCustom();
              }
            }}
          />
          <button
            type="button"
            className={ghostBtn}
            disabled={Boolean(pendingKeys["custom-add"]) || !customName.trim() || !customValue.trim()}
            onClick={() => void addCustom()}
          >
            {pendingKeys["custom-add"] ? <Loader2 className="h-4 w-4 animate-spin" /> : <Plus className="h-4 w-4" />}
            添加变量
          </button>
        </div>
      </SectionCard>

      {deleteTarget && (
        <div
          role="dialog"
          aria-modal="true"
          aria-labelledby="env-delete-title"
          className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4 backdrop-blur-xs"
          onClick={() => {
            if (!pendingKeys[`delete:${deleteTarget}`]) setDeleteTarget(null);
          }}
        >
          <div className="card w-full max-w-md p-5 shadow-xl" onClick={(e) => e.stopPropagation()}>
            <div className="flex items-center justify-between border-b border-gray-200 pb-3 dark:border-white/[0.08]">
              <h3 id="env-delete-title" className="text-sm font-semibold text-gray-900 dark:text-gray-100">
                删除自定义环境变量
              </h3>
              <button
                type="button"
                aria-label="关闭弹窗"
                disabled={Boolean(pendingKeys[`delete:${deleteTarget}`])}
                onClick={() => setDeleteTarget(null)}
                className="rounded-md p-1 text-gray-400 hover:bg-gray-100 hover:text-gray-700 disabled:opacity-50 dark:hover:bg-white/10 dark:hover:text-gray-200"
              >
                <X className="h-4 w-4" />
              </button>
            </div>
            <p className="mt-3 text-sm text-gray-600 dark:text-gray-300">
              确定删除环境变量{" "}
              <code className="font-mono font-semibold text-gray-900 dark:text-gray-100">{deleteTarget}</code>？
            </p>
            <div className="mt-5 flex justify-end gap-2">
              <button
                type="button"
                className={ghostBtn}
                disabled={Boolean(pendingKeys[`delete:${deleteTarget}`])}
                onClick={() => setDeleteTarget(null)}
              >
                取消
              </button>
              <button
                type="button"
                className={dangerBtn}
                disabled={Boolean(pendingKeys[`delete:${deleteTarget}`])}
                onClick={() => void confirmDeleteCustom()}
              >
                {pendingKeys[`delete:${deleteTarget}`] && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
                {pendingKeys[`delete:${deleteTarget}`] ? "删除中..." : "确认删除"}
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
