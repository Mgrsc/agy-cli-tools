export type ToastKind = "ok" | "error" | "info";

export interface ToastItem {
  id: number;
  kind: ToastKind;
  text: string;
}

type ToastListener = (items: ToastItem[]) => void;

const MAX_TOASTS = 4;
const DEFAULT_OK_DURATION_MS = 3200;
const DEFAULT_ERROR_DURATION_MS = 5200;

let nextToastId = 1;
let toasts: ToastItem[] = [];
const listeners = new Set<ToastListener>();
const timers = new Map<number, number>();

function emit(): void {
  const snapshot = [...toasts];
  for (const listener of listeners) {
    listener(snapshot);
  }
}

export function dismissToast(id: number): void {
  const timer = timers.get(id);
  if (timer !== undefined) {
    window.clearTimeout(timer);
    timers.delete(id);
  }
  const next = toasts.filter((item) => item.id !== id);
  if (next.length !== toasts.length) {
    toasts = next;
    emit();
  }
}

export function pushToast(kind: ToastKind, text: string, durationMs?: number): number {
  const trimmed = text.trim();
  if (!trimmed) return 0;

  const id = nextToastId++;
  const next = [...toasts, { id, kind, text: trimmed }];
  while (next.length > MAX_TOASTS) {
    const removed = next.shift();
    if (removed) {
      const oldTimer = timers.get(removed.id);
      if (oldTimer !== undefined) {
        window.clearTimeout(oldTimer);
        timers.delete(removed.id);
      }
    }
  }
  toasts = next;
  emit();

  if (typeof window !== "undefined") {
    const delay =
      durationMs ?? (kind === "error" ? DEFAULT_ERROR_DURATION_MS : DEFAULT_OK_DURATION_MS);
    if (delay > 0) {
      const timer = window.setTimeout(() => {
        dismissToast(id);
      }, delay);
      timers.set(id, timer);
    }
  }
  return id;
}

export function subscribeToasts(listener: ToastListener): () => void {
  listeners.add(listener);
  listener([...toasts]);
  return () => {
    listeners.delete(listener);
  };
}
