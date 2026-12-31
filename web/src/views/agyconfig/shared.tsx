import { ReactNode, useCallback, useEffect, useMemo, useState } from "react";
import { GitCompare, History, X } from "lucide-react";
import { AgyBackup, AgyBackupKind, api } from "../../api";
import { diffLines } from "../../lib/diff";
import { pushToast } from "../../lib/toast";

export const inputCls =
  "h-9 w-full rounded-lg border border-gray-200 bg-white px-3 text-sm text-gray-900 outline-none transition focus:border-zinc-500 focus:ring-2 focus:ring-zinc-500/15 dark:border-white/10 dark:bg-white/[0.04] dark:text-gray-100 dark:focus:border-zinc-400";
export const textareaCls =
  "w-full rounded-lg border border-gray-200 bg-white px-3 py-2 font-mono text-xs leading-relaxed text-gray-900 outline-none transition focus:border-zinc-500 focus:ring-2 focus:ring-zinc-500/15 dark:border-white/10 dark:bg-white/[0.04] dark:text-gray-100 dark:focus:border-zinc-400";
export const primaryBtn =
  "inline-flex h-9 items-center gap-2 rounded-lg bg-zinc-900 px-4 text-xs font-medium text-white shadow-2xs transition hover:bg-zinc-800 disabled:opacity-50 dark:bg-zinc-100 dark:text-zinc-900 dark:hover:bg-white";
export const ghostBtn =
  "inline-flex h-9 items-center gap-2 rounded-lg border border-gray-200 bg-white px-3 text-xs font-medium text-gray-700 transition hover:bg-gray-50 disabled:opacity-50 dark:border-white/10 dark:bg-white/[0.04] dark:text-gray-200 dark:hover:bg-white/[0.08]";
export const dangerBtn =
  "inline-flex h-9 items-center gap-2 rounded-lg border border-red-500/30 bg-red-50 px-3 text-xs font-medium text-red-600 transition hover:bg-red-100 disabled:opacity-50 dark:bg-red-500/10 dark:text-red-300 dark:hover:bg-red-500/20";

export const CHARS_PER_TOKEN = 3.5;

export function estTokens(text: string): number {
  return Math.ceil(text.length / CHARS_PER_TOKEN);
}

export function errMsg(e: unknown): string {
  const raw = e instanceof Error ? e.message : String(e);
  try {
    const parsed = JSON.parse(raw) as { error?: string };
    return parsed.error || raw;
  } catch {
    return raw;
  }
}

export interface Flash {
  kind: "ok" | "error";
  text: string;
}

export function Notice({ flash }: { flash: Flash | null }) {
  if (!flash) return null;
  const tone =
    flash.kind === "ok"
      ? "border-emerald-500/25 bg-emerald-50 text-emerald-700 dark:bg-emerald-500/15 dark:text-emerald-300"
      : "border-red-500/25 bg-red-50 text-red-700 dark:bg-red-500/15 dark:text-red-300";
  return (
    <div role="status" className={`rounded-xl border px-4 py-3 text-sm ${tone}`}>
      {flash.text}
    </div>
  );
}

export function useFlash() {
  const [flash, setFlash] = useState<Flash | null>(null);
  const ok = useCallback((text: string) => {
    setFlash({ kind: "ok", text });
    pushToast("ok", text);
  }, []);
  const fail = useCallback((e: unknown) => {
    const text = errMsg(e);
    setFlash({ kind: "error", text });
    pushToast("error", text);
  }, []);
  const clear = useCallback(() => setFlash(null), []);
  return { flash, ok, fail, clear };
}

interface SectionCardProps {
  title: string;
  desc?: ReactNode;
  actions?: ReactNode;
  children: ReactNode;
}

export function SectionCard({ title, desc, actions, children }: SectionCardProps) {
  return (
    <section className="card px-5 py-4">
      <div className="mb-3 flex flex-wrap items-start justify-between gap-3">
        <div>
          <h3 className="text-sm font-semibold text-gray-900 dark:text-gray-100">{title}</h3>
          {desc && <div className="mt-1 text-xs text-gray-500 dark:text-gray-400">{desc}</div>}
        </div>
        {actions}
      </div>
      {children}
    </section>
  );
}

export function Field({ label, hint, children }: { label: string; hint?: string; children: ReactNode }) {
  return (
    <label className="block space-y-1">
      <span className="text-xs font-medium text-gray-700 dark:text-gray-300">{label}</span>
      {children}
      {hint && <span className="block text-[11px] text-gray-400">{hint}</span>}
    </label>
  );
}

interface BackupsProps {
  kind: AgyBackupKind;
  refreshKey: number;
  onRestored: () => void;
}

export function BackupsList({ kind, refreshKey, onRestored }: BackupsProps) {
  const [items, setItems] = useState<AgyBackup[]>([]);
  const [open, setOpen] = useState(false);
  const { flash, ok, fail } = useFlash();

  useEffect(() => {
    api.agyBackups(kind).then(setItems).catch(fail);
  }, [kind, refreshKey, fail]);

  const restore = async (file: string) => {
    if (!window.confirm("用该备份覆盖当前配置？当前内容会先被自动备份。")) return;
    try {
      await api.agyRestoreBackup(kind, file);
      ok("已恢复备份");
      onRestored();
    } catch (e) {
      fail(e);
    }
  };

  return (
    <div className="space-y-2">
      <button type="button" className={ghostBtn} onClick={() => setOpen((v) => !v)}>
        <History className="h-4 w-4" />
        历史备份（{items.length}）
      </button>
      <Notice flash={flash} />
      {open && (
        <ul className="divide-y divide-gray-100 rounded-lg border border-gray-200 text-xs dark:divide-white/[0.06] dark:border-white/10">
          {items.length === 0 && <li className="px-3 py-2 text-gray-400">暂无备份</li>}
          {items.map((b) => (
            <li key={b.file} className="flex items-center justify-between gap-3 px-3 py-2">
              <span className="font-mono text-gray-600 dark:text-gray-300">
                {new Date(b.ts_ms).toLocaleString()} · {b.bytes} B
              </span>
              <button type="button" className={ghostBtn} onClick={() => restore(b.file)}>
                恢复
              </button>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

export function Badge({ children, tone = "gray" }: { children: ReactNode; tone?: "gray" | "blue" | "amber" | "green" }) {
  const tones = {
    gray: "bg-gray-100 text-gray-600 dark:bg-white/[0.06] dark:text-gray-300",
    blue: "bg-blue-50 text-blue-700 dark:bg-blue-500/15 dark:text-blue-300",
    amber: "bg-amber-50 text-amber-700 dark:bg-amber-500/15 dark:text-amber-300",
    green: "bg-emerald-50 text-emerald-700 dark:bg-emerald-500/15 dark:text-emerald-300",
  };
  return (
    <span className={`inline-flex items-center rounded-md px-2 py-0.5 text-[11px] font-medium ${tones[tone]}`}>
      {children}
    </span>
  );
}

interface ChipListProps {
  label: string;
  items: string[];
  placeholder: string;
  tone?: "gray" | "green" | "amber" | "red";
  onChange: (items: string[]) => void;
}

const CHIP_TONES = {
  gray: "bg-gray-100 text-gray-700 dark:bg-white/[0.08] dark:text-gray-200",
  green: "bg-emerald-50 text-emerald-700 dark:bg-emerald-500/15 dark:text-emerald-300",
  amber: "bg-amber-50 text-amber-700 dark:bg-amber-500/15 dark:text-amber-300",
  red: "bg-red-50 text-red-700 dark:bg-red-500/15 dark:text-red-300",
} as const;

export function ChipList({ label, items, placeholder, tone = "gray", onChange }: ChipListProps) {
  const [text, setText] = useState("");
  const add = () => {
    const value = text.trim();
    if (value && !items.includes(value)) onChange([...items, value]);
    setText("");
  };
  return (
    <div className="space-y-2">
      <div className="flex items-center justify-between text-xs font-medium text-gray-700 dark:text-gray-300">
        <span>{label}</span>
        {items.length > 0 && <span className="font-mono text-[11px] text-gray-400">{items.length}</span>}
      </div>
      <div className="flex min-h-9 flex-wrap gap-1.5 rounded-lg border border-gray-200 p-2 dark:border-white/10">
        {items.length === 0 && <span className="px-1 text-xs text-gray-400">暂无规则</span>}
        {items.map((item) => (
          <span
            key={item}
            className={`inline-flex items-center gap-1 rounded-md px-2 py-1 font-mono text-[11px] ${CHIP_TONES[tone]}`}
          >
            {item}
            <button
              type="button"
              aria-label={`移除 ${item}`}
              className="opacity-60 transition hover:text-red-500 hover:opacity-100"
              onClick={() => onChange(items.filter((i) => i !== item))}
            >
              <X className="h-3 w-3" />
            </button>
          </span>
        ))}
      </div>
      <div className="flex gap-1.5">
        <input
          aria-label={`添加${label}`}
          className={`${inputCls} font-mono`}
          placeholder={placeholder}
          value={text}
          onChange={(e) => setText(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.nativeEvent.isComposing) {
              e.preventDefault();
              add();
            }
          }}
        />
        <button
          type="button"
          className={`${ghostBtn} shrink-0 px-2.5`}
          disabled={!text.trim()}
          onClick={add}
        >
          添加
        </button>
      </div>
    </div>
  );
}

export function StatTile({
  label,
  value,
  active,
  dirty,
  onClick,
}: {
  label: string;
  value: string;
  active?: boolean;
  dirty?: boolean;
  onClick?: () => void;
}) {
  const cls = `card px-4 py-3 text-left transition ${
    onClick ? "cursor-pointer hover:border-gray-300 dark:hover:border-white/20" : ""
  } ${active ? "ring-1 ring-zinc-900/20 dark:ring-white/25" : ""}`;
  const body = (
    <>
      <div className="flex items-center justify-between gap-2 text-[11px] text-gray-500 dark:text-gray-400">
        <span>{label}</span>
        {dirty && <span className="h-1.5 w-1.5 rounded-full bg-amber-500" title="有未保存修改" />}
      </div>
      <div className="mt-1 truncate font-mono text-sm font-semibold text-gray-900 dark:text-gray-100" title={value}>
        {value}
      </div>
    </>
  );
  if (onClick) {
    return (
      <button type="button" onClick={onClick} className={cls}>
        {body}
      </button>
    );
  }
  return <div className={cls}>{body}</div>;
}

const DIFF_TONES = {
  eq: "text-gray-600 dark:text-gray-300",
  add: "bg-emerald-50 text-emerald-800 dark:bg-emerald-500/15 dark:text-emerald-200",
  del: "bg-red-50 text-red-800 dark:bg-red-500/15 dark:text-red-200",
  skip: "bg-gray-50 text-gray-400 dark:bg-white/[0.03]",
} as const;
const DIFF_MARKS = { eq: " ", add: "+", del: "-", skip: " " } as const;

export function DiffView({ before, after }: { before: string; after: string }) {
  const [open, setOpen] = useState(false);
  const result = useMemo(() => (open ? diffLines(before, after) : null), [open, before, after]);
  const changed = before !== after;
  return (
    <div className="space-y-2">
      <button type="button" className={ghostBtn} disabled={!changed} onClick={() => setOpen((v) => !v)}>
        <GitCompare className="h-4 w-4" />
        {open ? "隐藏差异" : "查看差异"}
        {changed && result && (
          <span className="font-mono">
            <span className="text-emerald-600 dark:text-emerald-400"> +{result.added}</span>
            <span className="text-red-600 dark:text-red-400"> -{result.removed}</span>
          </span>
        )}
      </button>
      {open && result && (
        <div className="max-h-[50vh] overflow-auto rounded-lg border border-gray-200 font-mono text-xs dark:border-white/10">
          {result.lines.length === 0 && <div className="px-3 py-2 text-gray-400">没有差异</div>}
          {result.lines.map((line, idx) => (
            <div key={idx} className={`flex whitespace-pre-wrap break-all px-2 ${DIFF_TONES[line.kind]}`}>
              <span className="w-9 shrink-0 select-none pr-2 text-right text-gray-400">{line.oldNo ?? ""}</span>
              <span className="w-9 shrink-0 select-none pr-2 text-right text-gray-400">{line.newNo ?? ""}</span>
              <span className="w-4 shrink-0 select-none">{DIFF_MARKS[line.kind]}</span>
              <span className="min-w-0 flex-1">{line.text}</span>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}
