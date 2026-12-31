import { useEffect, useState } from "react";
import { AlertCircle, CheckCircle2, Info, X } from "lucide-react";
import { ToastItem, dismissToast, subscribeToasts } from "../lib/toast";

export function ToastHost() {
  const [items, setItems] = useState<ToastItem[]>([]);

  useEffect(() => subscribeToasts(setItems), []);

  if (items.length === 0) return null;

  return (
    <div
      aria-live="polite"
      className="pointer-events-none fixed right-4 bottom-4 z-50 flex w-full max-w-sm flex-col gap-2"
    >
      {items.map((item) => {
        const tone =
          item.kind === "ok"
            ? "border-emerald-500/35 bg-white/95 text-emerald-800 dark:border-emerald-500/40 dark:bg-[#14191f]/95 dark:text-emerald-200"
            : item.kind === "error"
            ? "border-rose-500/40 bg-white/95 text-rose-800 dark:border-rose-500/45 dark:bg-[#1c1417]/95 dark:text-rose-200"
            : "border-blue-500/35 bg-white/95 text-blue-800 dark:border-blue-500/40 dark:bg-[#141821]/95 dark:text-blue-200";
        const Icon =
          item.kind === "ok"
            ? CheckCircle2
            : item.kind === "error"
            ? AlertCircle
            : Info;
        const iconTone =
          item.kind === "ok"
            ? "text-emerald-600 dark:text-emerald-400"
            : item.kind === "error"
            ? "text-rose-600 dark:text-rose-400"
            : "text-blue-600 dark:text-blue-400";

        return (
          <div
            key={item.id}
            role={item.kind === "error" ? "alert" : "status"}
            className={`pointer-events-auto flex items-start gap-2.5 rounded-xl border px-3.5 py-2.5 text-xs shadow-lg backdrop-blur ${tone}`}
          >
            <Icon className={`mt-0.5 h-4 w-4 shrink-0 ${iconTone}`} />
            <span className="min-w-0 flex-1 leading-relaxed break-words">{item.text}</span>
            <button
              type="button"
              onClick={() => dismissToast(item.id)}
              aria-label="关闭提示"
              className="rounded p-0.5 opacity-60 transition hover:bg-black/5 hover:opacity-100 dark:hover:bg-white/10"
            >
              <X className="h-3.5 w-3.5" />
            </button>
          </div>
        );
      })}
    </div>
  );
}
