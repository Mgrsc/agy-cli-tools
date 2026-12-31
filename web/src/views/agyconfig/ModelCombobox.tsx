import { useEffect, useMemo, useRef, useState } from "react";
import { Check, ChevronDown, X } from "lucide-react";
import { inputCls } from "./shared";

function groupModels(models: string[]) {
  const groups: Array<{ label: string; items: string[] }> = [
    { label: "Gemini", items: [] },
    { label: "Orchestrator", items: [] },
    { label: "Claude", items: [] },
    { label: "其他", items: [] },
  ];
  for (const m of models) {
    const low = m.toLowerCase();
    if (low.startsWith("gemini")) groups[0].items.push(m);
    else if (low.startsWith("orchestrator")) groups[1].items.push(m);
    else if (low.startsWith("claude")) groups[2].items.push(m);
    else groups[3].items.push(m);
  }
  return groups.filter((g) => g.items.length > 0);
}

interface ModelComboboxProps {
  value: string;
  options: string[];
  placeholder: string;
  excludeOrchestrator?: boolean;
  onChange: (next: string) => void;
}

export function ModelCombobox({
  value,
  options,
  placeholder,
  excludeOrchestrator = false,
  onChange,
}: ModelComboboxProps) {
  const [open, setOpen] = useState(false);
  const [filterText, setFilterText] = useState("");
  const containerRef = useRef<HTMLDivElement | null>(null);
  const inputRef = useRef<HTMLInputElement | null>(null);

  const candidates = useMemo(
    () =>
      excludeOrchestrator
        ? options.filter((m) => !m.toLowerCase().startsWith("orchestrator"))
        : options,
    [options, excludeOrchestrator]
  );

  const isCustom = value.trim() !== "" && !candidates.includes(value);

  const filteredGroups = useMemo(() => {
    const q = filterText.trim().toLowerCase();
    const matched = q ? candidates.filter((m) => m.toLowerCase().includes(q)) : candidates;
    return groupModels(matched);
  }, [candidates, filterText]);

  useEffect(() => {
    if (!open) return;
    const onPointerDown = (e: MouseEvent) => {
      if (containerRef.current && !containerRef.current.contains(e.target as Node)) {
        setOpen(false);
        setFilterText("");
      }
    };
    document.addEventListener("mousedown", onPointerDown);
    return () => document.removeEventListener("mousedown", onPointerDown);
  }, [open]);

  const selectValue = (next: string) => {
    onChange(next);
    setOpen(false);
    setFilterText("");
  };

  return (
    <div ref={containerRef} className="relative">
      <div className="relative flex items-center">
        <input
          ref={inputRef}
          role="combobox"
          aria-expanded={open}
          aria-autocomplete="list"
          className={`${inputCls} pr-14 font-mono text-xs`}
          value={value}
          placeholder={`跟随默认（${placeholder}）`}
          onFocus={() => {
            setOpen(true);
            setFilterText("");
          }}
          onChange={(e) => {
            onChange(e.target.value);
            setFilterText(e.target.value);
            if (!open) setOpen(true);
          }}
          onKeyDown={(e) => {
            if (e.key === "Escape") {
              setOpen(false);
              setFilterText("");
            } else if (e.key === "ArrowDown" && !open) {
              e.preventDefault();
              setOpen(true);
              setFilterText("");
            }
          }}
        />
        <div className="absolute right-1.5 flex items-center gap-0.5">
          {value && (
            <button
              type="button"
              aria-label="清空并跟随默认"
              title="清空（跟随默认）"
              onMouseDown={(e) => e.preventDefault()}
              onClick={() => selectValue("")}
              className="rounded p-1 text-gray-400 transition hover:bg-gray-100 hover:text-gray-700 dark:hover:bg-white/10 dark:hover:text-gray-200"
            >
              <X className="h-3.5 w-3.5" />
            </button>
          )}
          <button
            type="button"
            aria-label={open ? "收起模型列表" : "展开模型列表"}
            onMouseDown={(e) => e.preventDefault()}
            onClick={() => {
              const next = !open;
              setOpen(next);
              setFilterText("");
              if (next) inputRef.current?.focus();
            }}
            className="rounded p-1 text-gray-400 transition hover:bg-gray-100 hover:text-gray-700 dark:hover:bg-white/10 dark:hover:text-gray-200"
          >
            <ChevronDown className={`h-3.5 w-3.5 transition-transform ${open ? "rotate-180" : ""}`} />
          </button>
        </div>
      </div>

      {open && (
        <div
          role="listbox"
          className="absolute z-30 mt-1 max-h-64 w-full overflow-y-auto rounded-xl border border-gray-200 bg-white p-1.5 shadow-lg dark:border-white/10 dark:bg-[#16181d]"
        >
          <button
            type="button"
            role="option"
            aria-selected={value === ""}
            onMouseDown={(e) => e.preventDefault()}
            onClick={() => selectValue("")}
            className={`flex w-full items-center justify-between rounded-lg px-2.5 py-1.5 text-left text-xs transition ${
              value === ""
                ? "bg-zinc-900 font-medium text-white dark:bg-zinc-100 dark:text-zinc-900"
                : "text-gray-600 hover:bg-gray-100 dark:text-gray-300 dark:hover:bg-white/[0.06]"
            }`}
          >
            <span>（跟随默认）</span>
            {value === "" && <Check className="h-3.5 w-3.5 shrink-0" />}
          </button>

          {isCustom && (
            <div className="mt-1 flex items-center justify-between rounded-lg bg-amber-50/80 px-2.5 py-1.5 text-xs text-amber-800 dark:bg-amber-500/10 dark:text-amber-300">
              <span className="truncate font-mono">{value}</span>
              <span className="ml-2 shrink-0 text-[10px] opacity-80">当前自定义值</span>
            </div>
          )}

          {filteredGroups.map((group) => (
            <div key={group.label} className="mt-1.5">
              <div className="px-2.5 py-1 text-[10px] font-semibold uppercase tracking-wider text-gray-400">
                {group.label}
              </div>
              {group.items.map((item) => {
                const active = value === item;
                return (
                  <button
                    key={item}
                    type="button"
                    role="option"
                    aria-selected={active}
                    onMouseDown={(e) => e.preventDefault()}
                    onClick={() => selectValue(item)}
                    className={`flex w-full items-center justify-between rounded-lg px-2.5 py-1.5 text-left font-mono text-xs transition ${
                      active
                        ? "bg-zinc-900 font-medium text-white dark:bg-zinc-100 dark:text-zinc-900"
                        : "text-gray-700 hover:bg-gray-100 dark:text-gray-200 dark:hover:bg-white/[0.06]"
                    }`}
                  >
                    <span className="truncate">{item}</span>
                    {active && <Check className="h-3.5 w-3.5 shrink-0" />}
                  </button>
                );
              })}
            </div>
          ))}

          {filteredGroups.length === 0 && (
            <div className="px-2.5 py-3 text-center text-xs text-gray-400">
              无匹配预设，可直接保留当前输入作为自定义模型名
            </div>
          )}
        </div>
      )}
    </div>
  );
}
