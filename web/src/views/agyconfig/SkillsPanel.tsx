import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowDown,
  ArrowUp,
  ArrowUpDown,
  Check,
  Copy,
  FileText,
  Loader2,
  Plus,
  RotateCcw,
  Save,
  Search,
  Trash2,
  X,
} from "lucide-react";
import { AgySkill, api } from "../../api";
import { copyText } from "../../lib/clipboard";
import { pushToast } from "../../lib/toast";
import {
  Badge,
  DiffView,
  Field,
  SectionCard,
  dangerBtn,
  errMsg,
  estTokens,
  ghostBtn,
  inputCls,
  primaryBtn,
  textareaCls,
} from "./shared";

const SOURCE_ALL = "all";
const SKILL_NAME_PATTERN = /^[a-z0-9][a-z0-9-]{0,63}$/;
const FLASH_AUTO_DISMISS_MS = 4000;
const COPY_FEEDBACK_MS = 1500;
const DEFAULT_SKILL_DESC = "Describe when this skill should be used.";

type SortField = "name" | "source" | "desc_tokens";
type SortDir = "asc" | "desc";

interface FlashState {
  kind: "ok" | "error";
  text: string;
}

type PendingNav = { type: "open"; skill: AgySkill } | { type: "close" };

function formatYamlDescription(desc: string): string {
  const clean = desc.replace(/\r?\n/g, " ").trim();
  if (!clean) return DEFAULT_SKILL_DESC;
  if (/[:#"'[\]{},&*?|>!%@`]/.test(clean) || clean.startsWith("-") || clean.startsWith(" ")) {
    return JSON.stringify(clean);
  }
  return clean;
}

function skillTemplate(name: string, description: string): string {
  return `---\nname: ${name}\ndescription: ${formatYamlDescription(description)}\n---\n\n# ${name}\n\nInstructions go here.\n`;
}

function parseFrontmatter(text: string): { name: string | null; description: string | null } {
  const lines = text.split(/\r?\n/);
  if ((lines[0]?.trim() ?? "") !== "---") return { name: null, description: null };
  const block: string[] = [];
  for (let i = 1; i < lines.length; i += 1) {
    if (lines[i].trim() === "---") break;
    block.push(lines[i]);
  }
  let name: string | null = null;
  let description: string | null = null;
  let i = 0;
  while (i < block.length) {
    const line = block[i];
    i += 1;
    if (!line || /^\s/.test(line)) continue;
    const idx = line.indexOf(":");
    if (idx <= 0) continue;
    const key = line.slice(0, idx).trim();
    const rest = line.slice(idx + 1).trim();
    let value: string;
    if (rest === ">" || rest === ">-" || rest === "|" || rest === "|-") {
      const parts: string[] = [];
      while (i < block.length && (block[i] === "" || /^\s/.test(block[i]))) {
        const trimmed = block[i].trim();
        if (trimmed) parts.push(trimmed);
        i += 1;
      }
      value = parts.join(" ");
    } else {
      value = rest.replace(/^['"]+|['"]+$/g, "");
    }
    if (key === "name") name = value;
    if (key === "description") description = value;
  }
  return { name, description };
}

function validateSkillContent(skillName: string, content: string): string | null {
  const { name, description } = parseFrontmatter(content);
  if (name !== skillName) {
    return `Frontmatter 中的 name 必须与目录名一致（${skillName}）`;
  }
  if (!description || !description.trim()) {
    return "Frontmatter 中的 description 不能为空";
  }
  return null;
}

function sourceTone(source: string): "blue" | "green" | "gray" | "amber" {
  if (source === "user") return "blue";
  if (source === "builtin") return "gray";
  if (source.startsWith("plugin:")) return "amber";
  return "green";
}

function sourceLabel(source: string): string {
  if (source === SOURCE_ALL) return "全部";
  if (source === "user") return "用户";
  if (source === "builtin") return "内置";
  return source;
}

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  return `${(bytes / 1024).toFixed(1)} KB`;
}

export function SkillsPanel() {
  const [skills, setSkills] = useState<AgySkill[]>([]);
  const [loading, setLoading] = useState(true);
  const [source, setSource] = useState(SOURCE_ALL);
  const [query, setQuery] = useState("");
  const [sortField, setSortField] = useState<SortField>("name");
  const [sortDir, setSortDir] = useState<SortDir>("asc");

  const [selected, setSelected] = useState<AgySkill | null>(null);
  const [loadingPath, setLoadingPath] = useState<string | null>(null);
  const [content, setContent] = useState("");
  const [original, setOriginal] = useState("");
  const [saving, setSaving] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const [editorError, setEditorError] = useState<string | null>(null);
  const [pendingNav, setPendingNav] = useState<PendingNav | null>(null);
  const [copiedPath, setCopiedPath] = useState(false);

  const [createOpen, setCreateOpen] = useState(false);
  const [newName, setNewName] = useState("");
  const [newDesc, setNewDesc] = useState("");
  const [creating, setCreating] = useState(false);
  const [createError, setCreateError] = useState<string | null>(null);

  const [deleteConfirmOpen, setDeleteConfirmOpen] = useState(false);

  const [flash, setFlash] = useState<FlashState | null>(null);
  const flashTimerRef = useRef<number | null>(null);
  const copyTimerRef = useRef<number | null>(null);
  const openReqIdRef = useRef(0);
  const editorRef = useRef<HTMLDivElement | null>(null);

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
      .agySkills()
      .then(setSkills)
      .catch((e) => showFlash({ kind: "error", text: errMsg(e) }))
      .finally(() => setLoading(false));
  }, [showFlash]);

  useEffect(load, [load]);

  const dirty = selected !== null && selected.editable && content !== original;

  const contentValidationError = useMemo(
    () => (selected?.editable ? validateSkillContent(selected.name, content) : null),
    [selected, content]
  );

  const sourceCounts = useMemo(() => {
    const counts = new Map<string, number>();
    for (const s of skills) {
      counts.set(s.source, (counts.get(s.source) ?? 0) + 1);
    }
    return counts;
  }, [skills]);

  const sources = useMemo(() => [SOURCE_ALL, ...Array.from(sourceCounts.keys())], [sourceCounts]);

  const visible = useMemo(() => {
    const q = query.trim().toLowerCase();
    const filtered = skills.filter(
      (s) =>
        (source === SOURCE_ALL || s.source === source) &&
        (!q ||
          s.name.toLowerCase().includes(q) ||
          s.description.toLowerCase().includes(q) ||
          s.source.toLowerCase().includes(q) ||
          s.path.toLowerCase().includes(q))
    );
    const dir = sortDir === "asc" ? 1 : -1;
    return [...filtered].sort((a, b) => {
      if (sortField === "desc_tokens") return (a.desc_tokens - b.desc_tokens) * dir || a.name.localeCompare(b.name);
      if (sortField === "source") return a.source.localeCompare(b.source) * dir || a.name.localeCompare(b.name);
      return a.name.localeCompare(b.name) * dir;
    });
  }, [skills, source, query, sortField, sortDir]);

  const totalTokens = useMemo(() => visible.reduce((sum, s) => sum + s.desc_tokens, 0), [visible]);
  const allTokens = useMemo(() => skills.reduce((sum, s) => sum + s.desc_tokens, 0), [skills]);

  const createValidationError = useMemo(() => {
    const trimmed = newName.trim();
    if (!trimmed) return "请输入 Skill 名称";
    if (!SKILL_NAME_PATTERN.test(trimmed)) return "仅支持小写字母、数字和 -，且需以字母或数字开头（最长 64 位）";
    if (skills.some((s) => s.source === "user" && s.name === trimmed)) {
      return `已存在同名用户 Skill「${trimmed}」，请直接从列表中点击编辑`;
    }
    return null;
  }, [newName, skills]);

  const openSkillNow = useCallback(
    async (skill: AgySkill) => {
      const reqId = ++openReqIdRef.current;
      setPendingNav(null);
      setEditorError(null);
      setLoadingPath(skill.path);
      try {
        const res = await api.agySkillContent(skill.path);
        if (reqId !== openReqIdRef.current) return;
        setSelected(skill);
        setContent(res.content);
        setOriginal(res.content);
        requestAnimationFrame(() => {
          editorRef.current?.scrollIntoView({ behavior: "smooth", block: "nearest" });
        });
      } catch (e) {
        if (reqId !== openReqIdRef.current) return;
        showFlash({ kind: "error", text: errMsg(e) });
      } finally {
        if (reqId === openReqIdRef.current) setLoadingPath(null);
      }
    },
    [showFlash]
  );

  const requestOpenSkill = (skill: AgySkill) => {
    if (selected?.path === skill.path && !dirty) return;
    if (dirty) {
      setPendingNav({ type: "open", skill });
      return;
    }
    void openSkillNow(skill);
  };

  const requestCloseEditor = () => {
    if (saving || deleting) return;
    if (dirty) {
      setPendingNav({ type: "close" });
      return;
    }
    setSelected(null);
    setEditorError(null);
    setPendingNav(null);
  };

  const proceedPendingNav = () => {
    if (!pendingNav) return;
    const action = pendingNav;
    setPendingNav(null);
    if (action.type === "close") {
      setSelected(null);
      setEditorError(null);
    } else {
      void openSkillNow(action.skill);
    }
  };

  const save = useCallback(async () => {
    if (!selected || !selected.editable || !dirty || saving) return;
    const err = validateSkillContent(selected.name, content);
    if (err) {
      setEditorError(err);
      return;
    }
    setEditorError(null);
    setSaving(true);
    try {
      const updated = await api.agyPutSkill(selected.name, content);
      setSkills(updated);
      setOriginal(content);
      const refreshed = updated.find((s) => s.path === selected.path);
      if (refreshed) setSelected(refreshed);
      showFlash({ kind: "ok", text: `已保存 ${selected.name}（新会话生效，旧版本已备份）` });
    } catch (e) {
      setEditorError(errMsg(e));
    } finally {
      setSaving(false);
    }
  }, [selected, dirty, saving, content, showFlash]);

  const confirmDelete = async () => {
    if (!selected || deleting) return;
    setDeleting(true);
    try {
      const targetName = selected.name;
      setSkills(await api.agyDeleteSkill(targetName));
      setDeleteConfirmOpen(false);
      setSelected(null);
      setEditorError(null);
      setPendingNav(null);
      showFlash({ kind: "ok", text: `已删除 ${targetName}（已移入备份回收区）` });
    } catch (e) {
      setEditorError(errMsg(e));
      setDeleteConfirmOpen(false);
    } finally {
      setDeleting(false);
    }
  };

  const submitCreate = async () => {
    if (creating) return;
    if (createValidationError) {
      setCreateError(createValidationError);
      return;
    }
    const name = newName.trim();
    setCreateError(null);
    setCreating(true);
    try {
      const list = await api.agyPutSkill(name, skillTemplate(name, newDesc));
      setSkills(list);
      setCreateOpen(false);
      setNewName("");
      setNewDesc("");
      const created = list.find((s) => s.source === "user" && s.name === name);
      if (created) await openSkillNow(created);
      showFlash({ kind: "ok", text: `已创建 ${name}` });
    } catch (e) {
      setCreateError(errMsg(e));
    } finally {
      setCreating(false);
    }
  };

  const copyPath = async (path: string) => {
    if (await copyText(path)) {
      if (copyTimerRef.current !== null) window.clearTimeout(copyTimerRef.current);
      setCopiedPath(true);
      copyTimerRef.current = window.setTimeout(() => {
        setCopiedPath(false);
        copyTimerRef.current = null;
      }, COPY_FEEDBACK_MS);
    } else {
      showFlash({ kind: "error", text: "复制路径失败" });
    }
  };

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "s") {
        if (selected?.editable && !createOpen && !deleteConfirmOpen) {
          e.preventDefault();
          void save();
        }
        return;
      }
      if (e.key !== "Escape") return;
      if (deleteConfirmOpen) {
        if (!deleting) setDeleteConfirmOpen(false);
      } else if (createOpen) {
        if (!creating) setCreateOpen(false);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [selected, createOpen, deleteConfirmOpen, creating, deleting, save]);

  const toggleSort = (field: SortField) => {
    if (sortField === field) {
      setSortDir((d) => (d === "asc" ? "desc" : "asc"));
    } else {
      setSortField(field);
      setSortDir(field === "desc_tokens" ? "desc" : "asc");
    }
  };

  const renderSortIcon = (field: SortField) => {
    if (sortField !== field) return <ArrowUpDown className="h-3 w-3 opacity-40" />;
    return sortDir === "asc" ? <ArrowUp className="h-3 w-3" /> : <ArrowDown className="h-3 w-3" />;
  };

  const editorBodyTokens = useMemo(() => estTokens(content), [content]);

  return (
    <div className="space-y-5">
      <SectionCard
        title="Skills"
        desc={
          <div className="space-y-1">
            <div>
              仅名称与描述会在每次会话固定注入，正文按需加载。只有「用户」来源（非符号链接）可编辑。
            </div>
            {!loading && skills.length > 0 && (
              <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-[11px] text-gray-500 dark:text-gray-400">
                <span>
                  共 <strong className="font-mono text-gray-700 dark:text-gray-200">{skills.length}</strong> 个
                  {visible.length !== skills.length && (
                    <>
                      （当前显示 <span className="font-mono">{visible.length}</span> 个）
                    </>
                  )}
                </span>
                <span>
                  当前列表描述开销约{" "}
                  <strong className="font-mono text-gray-700 dark:text-gray-200">
                    {totalTokens.toLocaleString()}
                  </strong>{" "}
                  tokens
                  {visible.length !== skills.length && ` / 全部 ${allTokens.toLocaleString()} tokens`}
                </span>
              </div>
            )}
          </div>
        }
        actions={
          <button
            type="button"
            className={primaryBtn}
            onClick={() => {
              setCreateError(null);
              setCreateOpen(true);
            }}
          >
            <Plus className="h-4 w-4" />
            新建 Skill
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

        {!loading && skills.length > 0 && (
          <div className="mb-3 flex flex-wrap items-center gap-2">
            {sources.map((s) => {
              const count = s === SOURCE_ALL ? skills.length : (sourceCounts.get(s) ?? 0);
              return (
                <button
                  key={s}
                  type="button"
                  onClick={() => setSource(s)}
                  className={`inline-flex items-center gap-1.5 rounded-full px-3 py-1 text-xs font-medium transition ${
                    source === s
                      ? "bg-zinc-900 text-white dark:bg-zinc-100 dark:text-zinc-900"
                      : "bg-gray-100 text-gray-600 hover:bg-gray-200 dark:bg-white/[0.06] dark:text-gray-300 dark:hover:bg-white/[0.1]"
                  }`}
                >
                  <span>{sourceLabel(s)}</span>
                  <span className="font-mono text-[11px] opacity-75">{count}</span>
                </button>
              );
            })}
            <div className="relative ml-auto min-w-48 flex-1 sm:max-w-60 sm:flex-initial">
              <Search className="pointer-events-none absolute top-1/2 left-2.5 h-3.5 w-3.5 -translate-y-1/2 text-gray-400" />
              <input
                aria-label="搜索 skill"
                className={`${inputCls} pl-8 pr-7`}
                placeholder="搜索名称、描述或路径"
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
          <div className="space-y-2" aria-busy="true">
            {[0, 1, 2, 3].map((idx) => (
              <div
                key={idx}
                className="h-10 animate-pulse rounded-lg border border-gray-200/80 bg-gray-50/70 dark:border-white/[0.06] dark:bg-white/[0.02]"
              />
            ))}
          </div>
        ) : skills.length === 0 ? (
          <div className="flex flex-col items-center justify-center rounded-xl border border-dashed border-gray-200 px-6 py-10 text-center dark:border-white/10">
            <div className="mb-3 flex h-10 w-10 items-center justify-center rounded-full bg-gray-100 text-gray-500 dark:bg-white/[0.06] dark:text-gray-400">
              <FileText className="h-5 w-5" />
            </div>
            <div className="text-sm font-medium text-gray-800 dark:text-gray-200">尚未发现任何 Skill</div>
            <p className="mt-1 max-w-md text-xs text-gray-500 dark:text-gray-400">
              创建自定义 SKILL.md，把常用工作流和领域规范沉淀为按需加载的指令。
            </p>
            <button
              type="button"
              className={`${primaryBtn} mt-4`}
              onClick={() => {
                setCreateError(null);
                setCreateOpen(true);
              }}
            >
              <Plus className="h-4 w-4" />
              新建第一个 Skill
            </button>
          </div>
        ) : visible.length === 0 ? (
          <div className="flex flex-col items-center justify-center rounded-lg border border-gray-200/80 px-4 py-8 text-center dark:border-white/[0.08]">
            <div className="text-xs text-gray-500 dark:text-gray-400">没有匹配的 Skill</div>
            <button
              type="button"
              className={`${ghostBtn} mt-3`}
              onClick={() => {
                setSource(SOURCE_ALL);
                setQuery("");
              }}
            >
              重置筛选
            </button>
          </div>
        ) : (
          <div className="max-h-[380px] overflow-y-auto rounded-lg border border-gray-200 dark:border-white/10">
            <table className="w-full text-left text-xs">
              <thead className="sticky top-0 z-10 bg-gray-50 text-gray-500 dark:bg-[#15171c] dark:text-gray-400">
                <tr>
                  <th className="px-3 py-2">
                    <button
                      type="button"
                      onClick={() => toggleSort("name")}
                      className="inline-flex items-center gap-1 font-medium hover:text-gray-900 dark:hover:text-gray-100"
                    >
                      名称
                      {renderSortIcon("name")}
                    </button>
                  </th>
                  <th className="px-3 py-2">
                    <button
                      type="button"
                      onClick={() => toggleSort("source")}
                      className="inline-flex items-center gap-1 font-medium hover:text-gray-900 dark:hover:text-gray-100"
                    >
                      来源
                      {renderSortIcon("source")}
                    </button>
                  </th>
                  <th className="px-3 py-2 font-medium">描述</th>
                  <th className="px-3 py-2 text-right font-medium">大小</th>
                  <th className="px-3 py-2 text-right">
                    <button
                      type="button"
                      onClick={() => toggleSort("desc_tokens")}
                      className="inline-flex items-center gap-1 font-medium hover:text-gray-900 dark:hover:text-gray-100"
                    >
                      描述 tokens
                      {renderSortIcon("desc_tokens")}
                    </button>
                  </th>
                </tr>
              </thead>
              <tbody className="divide-y divide-gray-100 dark:divide-white/[0.06]">
                {visible.map((s) => {
                  const isSelected = selected?.path === s.path;
                  const isLoadingRow = loadingPath === s.path;
                  return (
                    <tr
                      key={s.path}
                      tabIndex={0}
                      onClick={() => requestOpenSkill(s)}
                      onKeyDown={(e) => {
                        if (e.key === "Enter" || e.key === " ") {
                          e.preventDefault();
                          requestOpenSkill(s);
                        }
                      }}
                      className={`cursor-pointer transition-colors hover:bg-gray-50 dark:hover:bg-white/[0.03] ${
                        isSelected ? "bg-blue-50/70 dark:bg-blue-500/10" : ""
                      }`}
                    >
                      <td className="px-3 py-2 font-mono font-medium text-gray-900 dark:text-gray-100">
                        <span className="inline-flex items-center gap-1.5">
                          {isLoadingRow && <Loader2 className="h-3 w-3 animate-spin text-blue-500" />}
                          {s.name}
                        </span>
                      </td>
                      <td className="whitespace-nowrap px-3 py-2">
                        <span
                          title={
                            s.is_symlink
                              ? "符号链接目录：仅支持只读预览，无法在此修改或删除"
                              : s.editable
                                ? "用户自定义 Skill，可编辑"
                                : "只读来源"
                          }
                        >
                          <Badge tone={sourceTone(s.source)}>
                            {s.is_symlink ? `${sourceLabel(s.source)} ↗` : sourceLabel(s.source)}
                          </Badge>
                        </span>
                      </td>
                      <td
                        className="max-w-md truncate px-3 py-2 text-gray-500 dark:text-gray-400"
                        title={s.description}
                      >
                        {s.description || <span className="text-gray-400">-</span>}
                      </td>
                      <td className="whitespace-nowrap px-3 py-2 text-right font-mono tabular-nums text-gray-500 dark:text-gray-400">
                        {formatBytes(s.bytes)}
                      </td>
                      <td className="whitespace-nowrap px-3 py-2 text-right font-mono tabular-nums">
                        {s.desc_tokens}
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}
      </SectionCard>

      {selected && (
        <div ref={editorRef}>
          <SectionCard
            title={`${selected.name} / SKILL.md`}
            desc={
              <div className="mt-1 space-y-1">
                <div className="flex flex-wrap items-center gap-1.5">
                  <Badge tone={sourceTone(selected.source)}>
                    {selected.is_symlink ? `${sourceLabel(selected.source)} ↗` : sourceLabel(selected.source)}
                  </Badge>
                  {!selected.editable && <Badge tone="gray">只读</Badge>}
                  {dirty && <Badge tone="amber">未保存</Badge>}
                  <span className="font-mono text-[11px] text-gray-400">
                    {content.length.toLocaleString()} 字符 · 约 {editorBodyTokens.toLocaleString()} tokens
                  </span>
                </div>
                <div className="flex items-center gap-1.5">
                  <span className="break-all font-mono text-[11px] text-gray-500 dark:text-gray-400">
                    {selected.path}
                  </span>
                  <button
                    type="button"
                    aria-label="复制文件路径"
                    title="复制文件路径"
                    onClick={() => void copyPath(selected.path)}
                    className="shrink-0 rounded p-0.5 text-gray-400 transition hover:bg-gray-100 hover:text-gray-700 dark:hover:bg-white/10 dark:hover:text-gray-200"
                  >
                    {copiedPath ? <Check className="h-3.5 w-3.5 text-emerald-500" /> : <Copy className="h-3.5 w-3.5" />}
                  </button>
                </div>
              </div>
            }
            actions={
              <div className="flex flex-wrap items-center gap-2">
                {selected.editable && (
                  <>
                    <button
                      type="button"
                      className={primaryBtn}
                      disabled={!dirty || saving || deleting || contentValidationError !== null}
                      title="快捷键 Cmd/Ctrl + S"
                      onClick={() => void save()}
                    >
                      {saving ? <Loader2 className="h-4 w-4 animate-spin" /> : <Save className="h-4 w-4" />}
                      {saving ? "保存中..." : "保存"}
                    </button>
                    <button
                      type="button"
                      className={ghostBtn}
                      disabled={!dirty || saving || deleting}
                      onClick={() => {
                        setContent(original);
                        setEditorError(null);
                        setPendingNav(null);
                      }}
                    >
                      <RotateCcw className="h-4 w-4" />
                      还原
                    </button>
                    <button
                      type="button"
                      className={dangerBtn}
                      disabled={saving || deleting}
                      onClick={() => setDeleteConfirmOpen(true)}
                    >
                      <Trash2 className="h-4 w-4" />
                      删除
                    </button>
                  </>
                )}
                <button
                  type="button"
                  className={ghostBtn}
                  disabled={saving || deleting}
                  onClick={requestCloseEditor}
                >
                  <X className="h-4 w-4" />
                  关闭
                </button>
              </div>
            }
          >
            {pendingNav && (
              <div className="mb-3 flex flex-wrap items-center justify-between gap-2 rounded-lg border border-amber-500/30 bg-amber-50 px-3 py-2 text-xs text-amber-800 dark:bg-amber-500/10 dark:text-amber-300">
                <span>
                  当前 <code className="font-mono font-semibold">{selected.name}</code> 有未保存修改，确定放弃并
                  {pendingNav.type === "close" ? "关闭编辑器" : `切换到 ${pendingNav.skill.name}`} 吗？
                </span>
                <div className="flex items-center gap-2">
                  <button type="button" className={ghostBtn} onClick={() => setPendingNav(null)}>
                    继续编辑
                  </button>
                  <button type="button" className={dangerBtn} onClick={proceedPendingNav}>
                    放弃修改
                  </button>
                </div>
              </div>
            )}

            {(editorError || (dirty && contentValidationError)) && (
              <div
                role="alert"
                className="mb-3 rounded-lg border border-red-500/25 bg-red-50 px-3 py-2 text-xs text-red-700 dark:bg-red-500/15 dark:text-red-300"
              >
                {editorError ?? contentValidationError}
              </div>
            )}

            <textarea
              aria-label="SKILL.md 内容"
              spellCheck={false}
              readOnly={!selected.editable}
              className={`${textareaCls} h-[50vh] resize-y`}
              value={content}
              onChange={(e) => {
                setContent(e.target.value);
                setEditorError(null);
                setPendingNav(null);
              }}
            />

            {selected.editable ? (
              <div className="mt-3 flex flex-wrap items-center justify-between gap-3">
                <DiffView before={original} after={content} />
                <span className="text-[11px] text-gray-400">
                  支持 <kbd className="rounded border border-gray-300 px-1 py-0.5 font-mono text-[10px] dark:border-white/15">Ctrl/⌘ + S</kbd>{" "}
                  保存，frontmatter 需保留同名 <code className="font-mono">name</code> 与非空 <code className="font-mono">description</code>
                </span>
              </div>
            ) : (
              <div className="mt-2 text-xs text-gray-400">
                {selected.is_symlink
                  ? "该 Skill 为符号链接目录，为防止误改源文件，此处仅支持只读预览。"
                  : "该来源为只读（内置、插件或非用户目录），仅支持预览。"}
              </div>
            )}
          </SectionCard>
        </div>
      )}

      {createOpen && (
        <div
          role="dialog"
          aria-modal="true"
          aria-labelledby="skill-create-title"
          className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4 backdrop-blur-xs"
          onClick={() => {
            if (!creating) setCreateOpen(false);
          }}
        >
          <div className="card w-full max-w-md p-5 shadow-xl" onClick={(e) => e.stopPropagation()}>
            <div className="flex items-center justify-between border-b border-gray-200 pb-3 dark:border-white/[0.08]">
              <h3 id="skill-create-title" className="text-sm font-semibold text-gray-900 dark:text-gray-100">
                新建 Skill
              </h3>
              <button
                type="button"
                aria-label="关闭弹窗"
                disabled={creating}
                onClick={() => setCreateOpen(false)}
                className="rounded-md p-1 text-gray-400 hover:bg-gray-100 hover:text-gray-700 disabled:opacity-50 dark:hover:bg-white/10 dark:hover:text-gray-200"
              >
                <X className="h-4 w-4" />
              </button>
            </div>

            <div className="mt-4 space-y-4">
              <Field label="名称" hint="小写字母、数字和 -，最长 64 位，将作为目录名与 frontmatter name">
                <input
                  autoFocus
                  className={`${inputCls} font-mono`}
                  placeholder="例如 code-review-helper"
                  value={newName}
                  disabled={creating}
                  onChange={(e) => {
                    setNewName(e.target.value);
                    setCreateError(null);
                  }}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" && !e.nativeEvent.isComposing && !createValidationError) {
                      e.preventDefault();
                      void submitCreate();
                    }
                  }}
                />
              </Field>

              <Field label="简介（可选）" hint="写入 frontmatter description，用于决定何时触发此 Skill">
                <input
                  className={inputCls}
                  placeholder={DEFAULT_SKILL_DESC}
                  value={newDesc}
                  disabled={creating}
                  onChange={(e) => setNewDesc(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" && !e.nativeEvent.isComposing && !createValidationError) {
                      e.preventDefault();
                      void submitCreate();
                    }
                  }}
                />
              </Field>

              {(createError || (newName.trim() && createValidationError)) && (
                <div
                  role="alert"
                  className="rounded-lg border border-red-500/25 bg-red-50 px-3 py-2 text-xs text-red-700 dark:bg-red-500/15 dark:text-red-300"
                >
                  {createError ?? createValidationError}
                </div>
              )}

              <div className="flex justify-end gap-2 pt-1">
                <button
                  type="button"
                  className={ghostBtn}
                  disabled={creating}
                  onClick={() => setCreateOpen(false)}
                >
                  取消
                </button>
                <button
                  type="button"
                  className={primaryBtn}
                  disabled={creating || createValidationError !== null}
                  onClick={() => void submitCreate()}
                >
                  {creating && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
                  {creating ? "创建中..." : "创建并编辑"}
                </button>
              </div>
            </div>
          </div>
        </div>
      )}

      {deleteConfirmOpen && selected && (
        <div
          role="dialog"
          aria-modal="true"
          aria-labelledby="skill-delete-title"
          className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4 backdrop-blur-xs"
          onClick={() => {
            if (!deleting) setDeleteConfirmOpen(false);
          }}
        >
          <div className="card w-full max-w-md p-5 shadow-xl" onClick={(e) => e.stopPropagation()}>
            <div className="flex items-center justify-between border-b border-gray-200 pb-3 dark:border-white/[0.08]">
              <h3 id="skill-delete-title" className="text-sm font-semibold text-gray-900 dark:text-gray-100">
                删除 Skill
              </h3>
              <button
                type="button"
                aria-label="关闭弹窗"
                disabled={deleting}
                onClick={() => setDeleteConfirmOpen(false)}
                className="rounded-md p-1 text-gray-400 hover:bg-gray-100 hover:text-gray-700 disabled:opacity-50 dark:hover:bg-white/10 dark:hover:text-gray-200"
              >
                <X className="h-4 w-4" />
              </button>
            </div>
            <p className="mt-3 text-sm text-gray-600 dark:text-gray-300">
              确定删除 <code className="font-mono font-semibold text-gray-900 dark:text-gray-100">{selected.name}</code>
              ？整个目录会被移入备份回收区，不会永久删除。
            </p>
            <div className="mt-5 flex justify-end gap-2">
              <button
                type="button"
                className={ghostBtn}
                disabled={deleting}
                onClick={() => setDeleteConfirmOpen(false)}
              >
                取消
              </button>
              <button
                type="button"
                className={dangerBtn}
                disabled={deleting}
                onClick={() => void confirmDelete()}
              >
                {deleting && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
                {deleting ? "删除中..." : "确认删除"}
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
