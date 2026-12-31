import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  AlertTriangle,
  Check,
  Copy,
  Loader2,
  Pencil,
  Plus,
  Search,
  Server,
  Trash2,
  X,
} from "lucide-react";
import { AgyMcpServer, api } from "../../api";
import { copyText } from "../../lib/clipboard";
import { pushToast } from "../../lib/toast";
import {
  Badge,
  BackupsList,
  Field,
  SectionCard,
  dangerBtn,
  errMsg,
  ghostBtn,
  inputCls,
  primaryBtn,
  textareaCls,
} from "./shared";

const SECRET_MASK = "********";
const NAME_PATTERN = /^[A-Za-z0-9._-]{1,64}$/;
const ENV_KEY_PATTERN = /^[A-Za-z_][A-Za-z0-9_]*$/;
const FLASH_AUTO_DISMISS_MS = 4000;
const COPY_FEEDBACK_MS = 1500;

type FilterTab = "all" | "enabled" | "disabled" | "user" | "plugin";

interface EnvRow {
  id: number;
  key: string;
  value: string;
  masked: boolean;
}

interface McpDraft {
  name: string;
  isNew: boolean;
  transport: "stdio" | "http";
  command: string;
  args: string;
  url: string;
  envRows: EnvRow[];
}

interface FlashState {
  kind: "ok" | "error";
  text: string;
}

let nextEnvRowId = 1;

function createEnvRow(key = "", value = "", masked = false): EnvRow {
  return { id: nextEnvRowId++, key, value, masked };
}

function createEmptyDraft(): McpDraft {
  return {
    name: "",
    isNew: true,
    transport: "stdio",
    command: "",
    args: "",
    url: "",
    envRows: [],
  };
}

function toDraft(s: AgyMcpServer): McpDraft {
  return {
    name: s.name,
    isNew: false,
    transport: s.transport,
    command: s.command ?? "",
    args: s.args.join("\n"),
    url: s.url ?? "",
    envRows: Object.entries(s.env).map(([k, v]) =>
      v === SECRET_MASK ? createEnvRow(k, "", true) : createEnvRow(k, v, false)
    ),
  };
}

function serializeDraft(d: McpDraft): string {
  return JSON.stringify({
    name: d.name,
    transport: d.transport,
    command: d.command,
    args: d.args,
    url: d.url,
    env: d.envRows.map((r) => [r.key, r.value, r.masked]),
  });
}

function validateDraft(draft: McpDraft): string | null {
  const name = draft.name.trim();
  if (!name) return "请输入服务名称";
  if (!NAME_PATTERN.test(name)) return "名称仅支持字母、数字、- _ .，长度 1–64 位";
  if (draft.transport === "stdio") {
    if (!draft.command.trim()) return "请输入启动命令";
  } else {
    const url = draft.url.trim();
    if (!url) return "请输入 HTTP 端点 URL";
    if (!/^https?:\/\//i.test(url)) return "URL 必须以 http:// 或 https:// 开头";
  }
  const seen = new Set<string>();
  for (const row of draft.envRows) {
    const key = row.key.trim();
    if (!key && !row.value && !row.masked) continue;
    if (!key) return "存在未填写名称的环境变量行";
    if (!ENV_KEY_PATTERN.test(key)) return `环境变量名不合法：${key}（仅支持字母、数字、下划线且不能以数字开头）`;
    if (seen.has(key)) return `环境变量重复：${key}`;
    seen.add(key);
  }
  return null;
}

function buildEnvPayload(rows: EnvRow[]): Record<string, string> {
  const out: Record<string, string> = {};
  for (const row of rows) {
    const key = row.key.trim();
    if (!key) continue;
    out[key] = row.masked && row.value === "" ? SECRET_MASK : row.value;
  }
  return out;
}

function formatEndpoint(s: AgyMcpServer): string {
  return s.transport === "stdio" ? [s.command, ...s.args].filter(Boolean).join(" ") : (s.url ?? "");
}

function sourceLabel(source: string): { text: string; tone: "blue" | "amber" | "gray" } {
  if (source === "user") return { text: "用户", tone: "blue" };
  if (source.startsWith("plugin:")) return { text: `${source} · 只读`, tone: "amber" };
  return { text: source, tone: "gray" };
}

export function McpPanel() {
  const [servers, setServers] = useState<AgyMcpServer[]>([]);
  const [loading, setLoading] = useState(true);
  const [pendingKeys, setPendingKeys] = useState<Record<string, boolean>>({});
  const setPending = useCallback((key: string, active: boolean) => {
    setPendingKeys((prev) => {
      if (active) return { ...prev, [key]: true };
      const { [key]: _removed, ...rest } = prev;
      return rest;
    });
  }, []);
  const saving = Boolean(pendingKeys.save);
  const [filter, setFilter] = useState<FilterTab>("all");
  const [query, setQuery] = useState("");
  const [draft, setDraft] = useState<McpDraft | null>(null);
  const [initialSnapshot, setInitialSnapshot] = useState("");
  const [formError, setFormError] = useState<string | null>(null);
  const [confirmDiscard, setConfirmDiscard] = useState(false);
  const [deleteTarget, setDeleteTarget] = useState<string | null>(null);
  const [copiedKey, setCopiedKey] = useState<string | null>(null);
  const [backupKey, setBackupKey] = useState(0);
  const [flash, setFlash] = useState<FlashState | null>(null);
  const flashTimerRef = useRef<number | null>(null);
  const copyTimerRef = useRef<number | null>(null);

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
      if (copyTimerRef.current !== null) window.clearTimeout(copyTimerRef.current);
    },
    []
  );

  const load = useCallback(() => {
    setLoading(true);
    api
      .agyMcp()
      .then(setServers)
      .catch((e) => showFlash({ kind: "error", text: errMsg(e) }))
      .finally(() => setLoading(false));
  }, [showFlash]);

  useEffect(load, [load]);

  const draftDirty = useMemo(
    () => draft !== null && serializeDraft(draft) !== initialSnapshot,
    [draft, initialSnapshot]
  );

  const openDraft = (next: McpDraft) => {
    setDraft(next);
    setInitialSnapshot(serializeDraft(next));
    setFormError(null);
    setConfirmDiscard(false);
  };

  const requestCloseDraft = useCallback(() => {
    if (saving) return;
    if (draftDirty && !confirmDiscard) {
      setConfirmDiscard(true);
      return;
    }
    setDraft(null);
    setFormError(null);
    setConfirmDiscard(false);
  }, [saving, draftDirty, confirmDiscard]);

  useEffect(() => {
    if (!draft && !deleteTarget) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      if (deleteTarget) {
        if (!pendingKeys[`delete:${deleteTarget}`]) setDeleteTarget(null);
      } else if (draft) {
        requestCloseDraft();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [draft, deleteTarget, pendingKeys, requestCloseDraft]);

  const stats = useMemo(() => {
    let enabled = 0;
    let tools = 0;
    let userCount = 0;
    let pluginCount = 0;
    for (const s of servers) {
      if (s.enabled) enabled += 1;
      tools += s.tool_count;
      if (s.source === "user") userCount += 1;
      else pluginCount += 1;
    }
    return { total: servers.length, enabled, disabled: servers.length - enabled, tools, userCount, pluginCount };
  }, [servers]);

  const visible = useMemo(() => {
    const q = query.trim().toLowerCase();
    return servers.filter((s) => {
      if (filter === "enabled" && !s.enabled) return false;
      if (filter === "disabled" && s.enabled) return false;
      if (filter === "user" && s.source !== "user") return false;
      if (filter === "plugin" && s.source === "user") return false;
      if (!q) return true;
      const endpoint = formatEndpoint(s).toLowerCase();
      return (
        s.name.toLowerCase().includes(q) ||
        s.source.toLowerCase().includes(q) ||
        (s.description?.toLowerCase().includes(q) ?? false) ||
        endpoint.includes(q)
      );
    });
  }, [servers, filter, query]);

  const duplicateUserName = useMemo(() => {
    if (!draft?.isNew) return false;
    const name = draft.name.trim();
    return Boolean(name) && servers.some((s) => s.source === "user" && s.name === name);
  }, [draft, servers]);

  const validationError = useMemo(() => (draft ? validateDraft(draft) : null), [draft]);

  const toggleEnabled = async (s: AgyMcpServer) => {
    const next = !s.enabled;
    const key = `toggle:${s.name}`;
    setPending(key, true);
    try {
      setServers(await api.agySetMcpEnabled(s.name, next));
      showFlash({ kind: "ok", text: `${s.name} 已${next ? "启用" : "停用"}（新会话生效）` });
    } catch (e) {
      showFlash({ kind: "error", text: errMsg(e) });
    } finally {
      setPending(key, false);
    }
  };

  const saveDraft = async () => {
    if (!draft) return;
    const err = validateDraft(draft);
    if (err) {
      setFormError(err);
      return;
    }
    setFormError(null);
    setPending("save", true);
    const env = buildEnvPayload(draft.envRows);
    const body =
      draft.transport === "stdio"
        ? {
            command: draft.command.trim(),
            args: draft.args
              .split("\n")
              .map((a) => a.trim())
              .filter(Boolean),
            env,
          }
        : { url: draft.url.trim(), env };
    const name = draft.name.trim();
    try {
      setServers(await api.agyPutMcp(name, body));
      setBackupKey((k) => k + 1);
      setDraft(null);
      setConfirmDiscard(false);
      showFlash({ kind: "ok", text: `已保存 ${name}（新会话生效）` });
    } catch (e) {
      setFormError(errMsg(e));
    } finally {
      setPending("save", false);
    }
  };

  const confirmDelete = async () => {
    if (!deleteTarget) return;
    const name = deleteTarget;
    const key = `delete:${name}`;
    setPending(key, true);
    try {
      setServers(await api.agyDeleteMcp(name));
      setBackupKey((k) => k + 1);
      setDeleteTarget(null);
      showFlash({ kind: "ok", text: `已删除 ${name}` });
    } catch (e) {
      showFlash({ kind: "error", text: errMsg(e) });
    } finally {
      setPending(key, false);
    }
  };

  const copyEndpoint = async (key: string, text: string) => {
    if (!text) return;
    if (await copyText(text)) {
      if (copyTimerRef.current !== null) window.clearTimeout(copyTimerRef.current);
      setCopiedKey(key);
      copyTimerRef.current = window.setTimeout(() => {
        setCopiedKey(null);
        copyTimerRef.current = null;
      }, COPY_FEEDBACK_MS);
    } else {
      showFlash({ kind: "error", text: "复制失败，请手动选中复制" });
    }
  };

  const filterTabs: { id: FilterTab; label: string; count: number }[] = [
    { id: "all", label: "全部", count: stats.total },
    { id: "enabled", label: "已启用", count: stats.enabled },
    { id: "disabled", label: "已停用", count: stats.disabled },
    { id: "user", label: "用户", count: stats.userCount },
    ...(stats.pluginCount > 0 ? [{ id: "plugin" as const, label: "插件只读", count: stats.pluginCount }] : []),
  ];

  const updateEnvRow = (id: number, patch: Partial<EnvRow>) => {
    setFormError(null);
    setConfirmDiscard(false);
    setDraft((prev) =>
      prev
        ? {
            ...prev,
            envRows: prev.envRows.map((r) => {
              if (r.id !== id) return r;
              const next = { ...r, ...patch };
              if (patch.key !== undefined && patch.key !== r.key) next.masked = false;
              return next;
            }),
          }
        : prev
    );
  };

  const removeEnvRow = (id: number) => {
    setFormError(null);
    setConfirmDiscard(false);
    setDraft((prev) => (prev ? { ...prev, envRows: prev.envRows.filter((r) => r.id !== id) } : prev));
  };

  const addEnvRow = () => {
    setFormError(null);
    setConfirmDiscard(false);
    setDraft((prev) => (prev ? { ...prev, envRows: [...prev.envRows, createEnvRow()] } : prev));
  };

  return (
    <div className="space-y-5">
      <SectionCard
        title="MCP 服务"
        desc={
          <div className="space-y-1">
            <div>
              来源：用户配置（<span className="font-mono">~/.gemini/config/mcp_config.json</span>
              ，可编辑）与插件自带（只读）。启用开关写入{" "}
              <span className="font-mono">mcp-server-enablement.json</span>，均仅对新会话生效。
            </div>
            {!loading && stats.total > 0 && (
              <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-[11px] text-gray-500 dark:text-gray-400">
                <span>
                  已启用 <strong className="font-mono text-emerald-600 dark:text-emerald-400">{stats.enabled}</strong> /{" "}
                  <span className="font-mono">{stats.total}</span>
                </span>
                {stats.tools > 0 && (
                  <span>
                    已缓存工具 <strong className="font-mono text-gray-700 dark:text-gray-200">{stats.tools}</strong> 个
                  </span>
                )}
              </div>
            )}
          </div>
        }
        actions={
          <button type="button" className={primaryBtn} onClick={() => openDraft(createEmptyDraft())}>
            <Plus className="h-4 w-4" />
            添加服务
          </button>
        }
      >
        {flash && (
          <div
            role="status"
            className={`mb-3 flex items-center justify-between gap-3 rounded-xl border px-4 py-2.5 text-sm ${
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

        {!loading && servers.length > 0 && (
          <div className="mb-3 flex flex-wrap items-center gap-2">
            {filterTabs.map((t) => (
              <button
                key={t.id}
                type="button"
                onClick={() => setFilter(t.id)}
                className={`inline-flex items-center gap-1.5 rounded-full px-3 py-1 text-xs font-medium transition ${
                  filter === t.id
                    ? "bg-zinc-900 text-white dark:bg-zinc-100 dark:text-zinc-900"
                    : "bg-gray-100 text-gray-600 hover:bg-gray-200 dark:bg-white/[0.06] dark:text-gray-300 dark:hover:bg-white/[0.1]"
                }`}
              >
                <span>{t.label}</span>
                <span className="font-mono text-[11px] opacity-75">{t.count}</span>
              </button>
            ))}
            <div className="relative ml-auto min-w-48 flex-1 sm:max-w-60 sm:flex-initial">
              <Search className="pointer-events-none absolute top-1/2 left-2.5 h-3.5 w-3.5 -translate-y-1/2 text-gray-400" />
              <input
                aria-label="搜索 MCP 服务"
                className={`${inputCls} pl-8 pr-7`}
                placeholder="搜索名称、描述或命令"
                value={query}
                onChange={(e) => setQuery(e.target.value)}
              />
              {query && (
                <button
                  type="button"
                  aria-label="清空搜索"
                  onClick={() => setQuery("")}
                  className="absolute top-1/2 right-2 -translate-y-1/2 rounded p-0.5 text-gray-400 hover:text-gray-600 dark:hover:text-gray-200"
                >
                  <X className="h-3.5 w-3.5" />
                </button>
              )}
            </div>
          </div>
        )}

        {loading ? (
          <div className="space-y-3" aria-busy="true">
            {[0, 1, 2].map((idx) => (
              <div
                key={idx}
                className="h-24 animate-pulse rounded-lg border border-gray-200/80 bg-gray-50/70 dark:border-white/[0.06] dark:bg-white/[0.02]"
              />
            ))}
          </div>
        ) : servers.length === 0 ? (
          <div className="flex flex-col items-center justify-center rounded-xl border border-dashed border-gray-200 px-6 py-10 text-center dark:border-white/10">
            <div className="mb-3 flex h-10 w-10 items-center justify-center rounded-full bg-gray-100 text-gray-500 dark:bg-white/[0.06] dark:text-gray-400">
              <Server className="h-5 w-5" />
            </div>
            <div className="text-sm font-medium text-gray-800 dark:text-gray-200">尚未配置任何 MCP 服务</div>
            <p className="mt-1 max-w-md text-xs text-gray-500 dark:text-gray-400">
              添加本地 stdio 命令或远程 HTTP 端点，为新会话提供扩展工具能力。
            </p>
            <button type="button" className={`${primaryBtn} mt-4`} onClick={() => openDraft(createEmptyDraft())}>
              <Plus className="h-4 w-4" />
              添加第一个 MCP 服务
            </button>
          </div>
        ) : visible.length === 0 ? (
          <div className="flex flex-col items-center justify-center rounded-lg border border-gray-200/80 px-4 py-8 text-center dark:border-white/[0.08]">
            <div className="text-xs text-gray-500 dark:text-gray-400">没有匹配的 MCP 服务</div>
            <button
              type="button"
              className={`${ghostBtn} mt-3`}
              onClick={() => {
                setFilter("all");
                setQuery("");
              }}
            >
              重置筛选
            </button>
          </div>
        ) : (
          <div className="space-y-3">
            {visible.map((s) => {
              const itemKey = `${s.source}:${s.name}`;
              const endpoint = formatEndpoint(s);
              const envKeys = Object.keys(s.env);
              const src = sourceLabel(s.source);
              const isToggling = Boolean(pendingKeys[`toggle:${s.name}`]);
              const isDeleting = Boolean(pendingKeys[`delete:${s.name}`]);
              const itemBusy = isToggling || isDeleting;
              const isEditing = draft !== null && !draft.isNew && draft.name === s.name;

              return (
                <div
                  key={itemKey}
                  className={`flex flex-wrap items-start justify-between gap-3 rounded-lg border px-4 py-3 transition-colors ${
                    isEditing
                      ? "border-blue-500/50 bg-blue-50/30 ring-1 ring-blue-500/20 dark:border-blue-400/40 dark:bg-blue-500/[0.06]"
                      : s.enabled
                        ? "border-gray-200 dark:border-white/10"
                        : "border-gray-200/80 bg-gray-50/70 dark:border-white/[0.06] dark:bg-white/[0.02]"
                  }`}
                >
                  <div className={`min-w-0 flex-1 space-y-2 transition-opacity ${s.enabled ? "" : "opacity-60"}`}>
                    <div className="flex flex-wrap items-center gap-1.5">
                      <span className="font-mono text-sm font-semibold text-gray-900 dark:text-gray-100">
                        {s.name}
                      </span>
                      <Badge tone={src.tone}>{src.text}</Badge>
                      <Badge>{s.transport}</Badge>
                      {s.tool_count > 0 && <Badge tone="green">{s.tool_count} 个工具</Badge>}
                      {s.command_found === false && (
                        <Badge tone="amber">
                          <AlertTriangle className="mr-1 h-3 w-3" />
                          PATH 中未找到命令
                        </Badge>
                      )}
                    </div>

                    {s.description && (
                      <p className="text-xs leading-relaxed text-gray-600 dark:text-gray-300">{s.description}</p>
                    )}

                    {endpoint && (
                      <div className="flex items-center gap-2 rounded-md bg-gray-50 px-2.5 py-1.5 dark:bg-white/[0.03]">
                        <code className="min-w-0 flex-1 break-words font-mono text-xs text-gray-600 dark:text-gray-300">
                          {endpoint}
                        </code>
                        <button
                          type="button"
                          aria-label={`复制 ${s.name} 启动配置`}
                          title="复制命令或 URL"
                          onClick={() => void copyEndpoint(itemKey, endpoint)}
                          className="shrink-0 rounded p-1 text-gray-400 transition hover:bg-gray-200/70 hover:text-gray-700 dark:hover:bg-white/10 dark:hover:text-gray-200"
                        >
                          {copiedKey === itemKey ? (
                            <Check className="h-3.5 w-3.5 text-emerald-500" />
                          ) : (
                            <Copy className="h-3.5 w-3.5" />
                          )}
                        </button>
                      </div>
                    )}

                    {envKeys.length > 0 && (
                      <div className="flex flex-wrap items-center gap-1.5 text-[11px] text-gray-400">
                        <span>env:</span>
                        {envKeys.map((k) => (
                          <span
                            key={k}
                            className="rounded bg-gray-100 px-1.5 py-0.5 font-mono text-[10px] text-gray-600 dark:bg-white/[0.06] dark:text-gray-300"
                          >
                            {k}
                          </span>
                        ))}
                      </div>
                    )}
                  </div>

                  <div className="flex shrink-0 items-center gap-2">
                    <button
                      type="button"
                      role="switch"
                      aria-checked={s.enabled}
                      aria-label={`${s.enabled ? "停用" : "启用"} ${s.name}`}
                      disabled={itemBusy}
                      onClick={() => void toggleEnabled(s)}
                      className={`inline-flex h-9 cursor-pointer items-center gap-2 rounded-lg border px-3 text-xs font-medium transition focus:outline-none focus:ring-2 focus:ring-zinc-400/40 disabled:cursor-not-allowed disabled:opacity-50 ${
                        s.enabled
                          ? "border-emerald-500/25 bg-emerald-50/70 text-emerald-700 hover:bg-emerald-50 dark:border-emerald-500/30 dark:bg-emerald-500/10 dark:text-emerald-300 dark:hover:bg-emerald-500/15"
                          : "border-gray-200 bg-white text-gray-500 hover:bg-gray-50 hover:text-gray-700 dark:border-white/10 dark:bg-white/[0.04] dark:text-gray-400 dark:hover:bg-white/[0.08] dark:hover:text-gray-200"
                      }`}
                    >
                      {isToggling ? (
                        <Loader2 className="h-3.5 w-3.5 animate-spin" />
                      ) : (
                        <span
                          className={`relative inline-flex h-4 w-7 shrink-0 items-center rounded-full transition-colors ${
                            s.enabled ? "bg-emerald-500" : "bg-gray-300 dark:bg-white/20"
                          }`}
                        >
                          <span
                            className={`inline-block h-3 w-3 transform rounded-full bg-white shadow-xs transition-transform ${
                              s.enabled ? "translate-x-3.5" : "translate-x-0.5"
                            }`}
                          />
                        </span>
                      )}
                      <span>{s.enabled ? "已启用" : "已停用"}</span>
                    </button>
                    {s.editable && (
                      <>
                        <button
                          type="button"
                          className={ghostBtn}
                          disabled={itemBusy}
                          onClick={() => openDraft(toDraft(s))}
                        >
                          <Pencil className="h-4 w-4" />
                          编辑
                        </button>
                        <button
                          type="button"
                          className={dangerBtn}
                          disabled={itemBusy}
                          onClick={() => setDeleteTarget(s.name)}
                        >
                          <Trash2 className="h-4 w-4" />
                          删除
                        </button>
                      </>
                    )}
                  </div>
                </div>
              );
            })}
          </div>
        )}

        <div className="mt-4">
          <BackupsList kind="mcp" refreshKey={backupKey} onRestored={load} />
        </div>
      </SectionCard>

      {draft && (
        <div
          role="dialog"
          aria-modal="true"
          aria-labelledby="mcp-editor-title"
          className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4 backdrop-blur-xs"
          onClick={requestCloseDraft}
        >
          <div
            className="card flex max-h-[90vh] w-full max-w-2xl flex-col shadow-xl"
            onClick={(e) => e.stopPropagation()}
          >
            <div className="flex items-center justify-between border-b border-gray-200 px-5 py-3.5 dark:border-white/[0.08]">
              <h3 id="mcp-editor-title" className="text-sm font-semibold text-gray-900 dark:text-gray-100">
                {draft.isNew ? "添加 MCP 服务" : `编辑 ${draft.name}`}
              </h3>
              <button
                type="button"
                aria-label="关闭弹窗"
                disabled={saving}
                onClick={requestCloseDraft}
                className="rounded-md p-1 text-gray-400 transition hover:bg-gray-100 hover:text-gray-700 disabled:opacity-50 dark:hover:bg-white/10 dark:hover:text-gray-200"
              >
                <X className="h-4 w-4" />
              </button>
            </div>

            <div className="space-y-4 overflow-y-auto px-5 py-4">
              <div className="grid gap-4 md:grid-cols-2">
                <Field label="名称" hint="字母、数字、- _ .，最长 64 位">
                  <input
                    className={`${inputCls} font-mono`}
                    placeholder="例如 context7"
                    value={draft.name}
                    disabled={!draft.isNew || saving}
                    onChange={(e) => {
                      setFormError(null);
                      setConfirmDiscard(false);
                      setDraft({ ...draft, name: e.target.value });
                    }}
                  />
                  {duplicateUserName && (
                    <span className="block text-[11px] text-amber-600 dark:text-amber-400">
                      已存在同名用户服务，保存将覆盖原配置（旧配置会自动备份）。
                    </span>
                  )}
                </Field>

                <div className="space-y-1">
                  <span className="block text-xs font-medium text-gray-700 dark:text-gray-300">传输方式</span>
                  <div className="grid h-9 grid-cols-2 gap-1 rounded-lg border border-gray-200 bg-gray-50 p-0.5 dark:border-white/10 dark:bg-white/[0.03]">
                    {(
                      [
                        { id: "stdio", label: "stdio（本地命令）" },
                        { id: "http", label: "http（远程 URL）" },
                      ] as const
                    ).map((opt) => (
                      <button
                        key={opt.id}
                        type="button"
                        disabled={saving}
                        onClick={() => {
                          setFormError(null);
                          setConfirmDiscard(false);
                          setDraft({ ...draft, transport: opt.id });
                        }}
                        className={`rounded-md text-xs font-medium transition ${
                          draft.transport === opt.id
                            ? "bg-white text-gray-900 shadow-2xs dark:bg-zinc-100 dark:text-zinc-900"
                            : "text-gray-500 hover:text-gray-800 dark:text-gray-400 dark:hover:text-gray-200"
                        }`}
                      >
                        {opt.label}
                      </button>
                    ))}
                  </div>
                </div>
              </div>

              {draft.transport === "stdio" ? (
                <div className="grid gap-4 md:grid-cols-2">
                  <Field label="命令" hint="例如 npx、node、/usr/bin/foo">
                    <input
                      className={`${inputCls} font-mono`}
                      placeholder="npx"
                      value={draft.command}
                      disabled={saving}
                      onChange={(e) => {
                        setFormError(null);
                        setConfirmDiscard(false);
                        setDraft({ ...draft, command: e.target.value });
                      }}
                    />
                  </Field>
                  <Field label="参数" hint="每行一个参数">
                    <textarea
                      rows={3}
                      className={textareaCls}
                      placeholder={"-y\n@modelcontextprotocol/server-filesystem"}
                      value={draft.args}
                      disabled={saving}
                      onChange={(e) => {
                        setFormError(null);
                        setConfirmDiscard(false);
                        setDraft({ ...draft, args: e.target.value });
                      }}
                    />
                  </Field>
                </div>
              ) : (
                <Field label="URL" hint="Streamable HTTP 端点，必须以 http:// 或 https:// 开头">
                  <input
                    className={`${inputCls} font-mono`}
                    placeholder="https://example.com/mcp"
                    value={draft.url}
                    disabled={saving}
                    onChange={(e) => {
                      setFormError(null);
                      setConfirmDiscard(false);
                      setDraft({ ...draft, url: e.target.value });
                    }}
                  />
                </Field>
              )}

              <div className="space-y-2">
                <div className="flex items-center justify-between">
                  <div>
                    <div className="text-xs font-medium text-gray-700 dark:text-gray-300">环境变量</div>
                    <div className="text-[11px] text-gray-400">
                      已脱敏的密钥留空即沿用原值，输入新值才会覆盖。
                    </div>
                  </div>
                  <button
                    type="button"
                    className={ghostBtn}
                    disabled={saving}
                    onClick={addEnvRow}
                  >
                    <Plus className="h-3.5 w-3.5" />
                    添加变量
                  </button>
                </div>

                {draft.envRows.length === 0 ? (
                  <div className="rounded-lg border border-dashed border-gray-200 px-3 py-2.5 text-xs text-gray-400 dark:border-white/10">
                    暂无环境变量
                  </div>
                ) : (
                  <div className="space-y-2">
                    {draft.envRows.map((row) => (
                      <div key={row.id} className="flex items-center gap-2">
                        <input
                          aria-label="环境变量名"
                          className={`${inputCls} w-2/5 font-mono text-xs`}
                          placeholder="KEY"
                          value={row.key}
                          disabled={saving}
                          onChange={(e) => updateEnvRow(row.id, { key: e.target.value })}
                        />
                        <input
                          aria-label="环境变量值"
                          className={`${inputCls} flex-1 font-mono text-xs`}
                          placeholder={row.masked ? "已保存（留空沿用原值）" : "VALUE"}
                          value={row.value}
                          disabled={saving}
                          onChange={(e) => updateEnvRow(row.id, { value: e.target.value })}
                        />
                        <button
                          type="button"
                          aria-label={`移除环境变量 ${row.key || "行"}`}
                          disabled={saving}
                          onClick={() => removeEnvRow(row.id)}
                          className="inline-flex h-9 w-9 shrink-0 items-center justify-center rounded-lg border border-gray-200 text-gray-400 transition hover:border-red-500/30 hover:bg-red-50 hover:text-red-600 disabled:opacity-50 dark:border-white/10 dark:hover:bg-red-500/10 dark:hover:text-red-300"
                        >
                          <Trash2 className="h-3.5 w-3.5" />
                        </button>
                      </div>
                    ))}
                  </div>
                )}
              </div>

              <div className="rounded-lg border border-amber-500/30 bg-amber-50 px-3 py-2 text-xs text-amber-800 dark:bg-amber-500/10 dark:text-amber-300">
                MCP 命令会在 agy 启动时以你的用户权限执行，请只添加可信的命令。
              </div>

              {formError && (
                <div
                  role="alert"
                  className="rounded-lg border border-red-500/25 bg-red-50 px-3 py-2 text-xs text-red-700 dark:bg-red-500/15 dark:text-red-300"
                >
                  {formError}
                </div>
              )}

              {confirmDiscard && (
                <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-amber-500/30 bg-amber-50 px-3 py-2 text-xs text-amber-800 dark:bg-amber-500/10 dark:text-amber-300">
                  <span>当前有未保存的修改，确定放弃并关闭吗？</span>
                  <div className="flex items-center gap-2">
                    <button type="button" className={ghostBtn} onClick={() => setConfirmDiscard(false)}>
                      继续编辑
                    </button>
                    <button
                      type="button"
                      className={dangerBtn}
                      onClick={() => {
                        setDraft(null);
                        setFormError(null);
                        setConfirmDiscard(false);
                      }}
                    >
                      放弃修改
                    </button>
                  </div>
                </div>
              )}
            </div>

            <div className="flex items-center justify-between gap-3 border-t border-gray-200 px-5 py-3 dark:border-white/[0.08]">
              <span className="truncate text-[11px] text-gray-400">
                {validationError ?? "保存后自动备份旧配置，新会话生效"}
              </span>
              <div className="flex shrink-0 items-center gap-2">
                <button
                  type="button"
                  className={ghostBtn}
                  disabled={saving}
                  onClick={requestCloseDraft}
                >
                  取消
                </button>
                <button
                  type="button"
                  className={primaryBtn}
                  disabled={saving || validationError !== null}
                  onClick={() => void saveDraft()}
                >
                  {saving && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
                  {saving ? "保存中..." : "保存"}
                </button>
              </div>
            </div>
          </div>
        </div>
      )}

      {deleteTarget && (
        <div
          role="dialog"
          aria-modal="true"
          aria-labelledby="mcp-delete-title"
          className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4 backdrop-blur-xs"
          onClick={() => {
            if (!pendingKeys[`delete:${deleteTarget}`]) setDeleteTarget(null);
          }}
        >
          <div className="card w-full max-w-md p-5 shadow-xl" onClick={(e) => e.stopPropagation()}>
            <div className="flex items-center justify-between border-b border-gray-200 pb-3 dark:border-white/[0.08]">
              <h3 id="mcp-delete-title" className="text-sm font-semibold text-gray-900 dark:text-gray-100">
                删除 MCP 服务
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
              确定删除 <code className="font-mono font-semibold text-gray-900 dark:text-gray-100">{deleteTarget}</code>
              ？删除前会自动备份当前配置，可随时从历史备份恢复。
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
                onClick={() => void confirmDelete()}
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
