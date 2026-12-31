import type { FilterState } from "../api";

export const TAB_IDS = [
  "overview",
  "accounts",
  "advisor",
  "requests",
  "sessions",
  "tools",
  "pricing",
  "statusline",
  "agyconfig",
] as const;

export type TabId = (typeof TAB_IDS)[number];

export const DEFAULT_RANGE = "30d";
const THEME_STORAGE_KEY = "agy-tools-theme";
const FILTER_KEYS = ["range", "project", "model", "account"] as const;

export function readTabFromHash(): TabId {
  const raw = window.location.hash.replace(/^#\/?/, "");
  return (TAB_IDS as readonly string[]).includes(raw) ? (raw as TabId) : "overview";
}

export function readFilterFromQuery(): FilterState {
  const params = new URLSearchParams(window.location.search);
  return {
    range: params.get("range") || DEFAULT_RANGE,
    project: params.get("project") || "",
    model: params.get("model") || "",
    account: params.get("account") || "",
  };
}

export function writeUrlState(tab: TabId, filter: FilterState): void {
  const params = new URLSearchParams();
  for (const key of FILTER_KEYS) {
    const value = filter[key];
    if (value && !(key === "range" && value === DEFAULT_RANGE)) {
      params.set(key, value);
    }
  }
  const query = params.toString();
  const next = `${window.location.pathname}${query ? `?${query}` : ""}#/${tab}`;
  if (next !== `${window.location.pathname}${window.location.search}${window.location.hash}`) {
    window.history.replaceState(null, "", next);
  }
}

export function readStoredTheme(): boolean {
  try {
    const stored = window.localStorage.getItem(THEME_STORAGE_KEY);
    if (stored === "dark") return true;
    if (stored === "light") return false;
  } catch {
    return window.matchMedia("(prefers-color-scheme: dark)").matches;
  }
  return window.matchMedia("(prefers-color-scheme: dark)").matches;
}

export function storeTheme(dark: boolean): void {
  try {
    window.localStorage.setItem(THEME_STORAGE_KEY, dark ? "dark" : "light");
  } catch {
    return;
  }
}
