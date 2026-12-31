const MS_PER_DAY = 86_400_000;
const MIN_PERCENT_BASE = 0;

function startOfDay(d: Date): Date {
  return new Date(d.getFullYear(), d.getMonth(), d.getDate());
}

function addDays(d: Date, days: number): Date {
  return new Date(d.getFullYear(), d.getMonth(), d.getDate() + days);
}

function parseIsoDay(value: string): Date | null {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(value);
  return m ? new Date(Number(m[1]), Number(m[2]) - 1, Number(m[3])) : null;
}

export function toIsoDay(d: Date): string {
  const mm = String(d.getMonth() + 1).padStart(2, "0");
  const dd = String(d.getDate()).padStart(2, "0");
  return `${d.getFullYear()}-${mm}-${dd}`;
}

function currentWindow(range: string, now: Date): [Date, Date] | null {
  const today = startOfDay(now);
  switch (range) {
    case "today":
    case "1d":
      return [today, today];
    case "yesterday":
      return [addDays(today, -1), addDays(today, -1)];
    case "7d":
      return [addDays(today, -6), today];
    case "14d":
      return [addDays(today, -13), today];
    case "30d":
      return [addDays(today, -29), today];
    case "90d":
      return [addDays(today, -89), today];
    case "month":
      return [new Date(today.getFullYear(), today.getMonth(), 1), today];
    default: {
      const [a, b] = range.split("..");
      const from = a ? parseIsoDay(a) : null;
      const to = b ? parseIsoDay(b) : null;
      return from && to ? [from, to] : null;
    }
  }
}

export function previousRange(range: string, now: Date = new Date()): string | null {
  const window = currentWindow(range, now);
  if (!window) return null;
  const [from, to] = window;
  const lengthDays = Math.round((to.getTime() - from.getTime()) / MS_PER_DAY) + 1;
  const prevTo = addDays(from, -1);
  const prevFrom = addDays(prevTo, -(lengthDays - 1));
  return `${toIsoDay(prevFrom)}..${toIsoDay(prevTo)}`;
}

export function deltaPercent(current: number, previous: number): number | null {
  if (previous <= MIN_PERCENT_BASE) return null;
  return ((current - previous) / previous) * 100;
}
