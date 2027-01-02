export interface FilterState {
  range: string;
  project: string;
  model: string;
  account: string;
}

export interface VariantBreakdown {
  variant: string;
  model_version: string;
  requests: number;
  share_pct: number;
}

export interface ModelRow {
  model: string;
  model_family: string;
  requests: number;
  input_tokens: number;
  cache_read_tokens: number;
  output_tokens: number;
  total_tokens: number;
  cache_hit_rate_pct: number;
  estimated_cost_usd: number;
  pricing_source: string;
  matched_price_key: string;
  error_requests: number;
  variants?: VariantBreakdown[];
}

export interface ProjectRow {
  project_name: string;
  workspace_path: string;
  sessions: number;
  requests: number;
  input_tokens: number;
  cache_read_tokens: number;
  output_tokens: number;
  total_tokens: number;
  cache_hit_rate_pct: number;
  estimated_cost_usd: number;
}

export interface AccountRow {
  account_email: string;
  plan_tier: string;
  sessions: number;
  requests: number;
  input_tokens: number;
  cache_read_tokens: number;
  output_tokens: number;
  total_tokens: number;
  cache_hit_rate_pct: number;
  estimated_cost_usd: number;
}

export interface SummaryStats {
  total_requests: number;
  token_tracked_requests: number;
  priced_requests: number;
  priced_coverage_pct: number;
  session_count: number;
  project_count: number;
  model_count: number;
  input_tokens: number;
  cache_read_tokens: number;
  output_tokens: number;
  total_tokens: number;
  cache_hit_rate_pct: number;
  estimated_cost_usd: number;
  input_cost_usd: number;
  cache_read_cost_usd: number;
  output_cost_usd: number;
  error_requests: number;
  tool_calls_total: number;
  top_models: ModelRow[];
  top_projects: ProjectRow[];
}

export interface TimeSeriesPoint {
  bucket: string;
  requests: number;
  input_tokens: number;
  cache_read_tokens: number;
  output_tokens: number;
  total_tokens: number;
  estimated_cost_usd: number;
  cache_hit_rate_pct: number;
}

export interface SessionRow {
  conversation_id: string;
  title: string;
  project_name: string;
  workspace_path: string;
  parent_conversation_id: string;
  root_conversation_id: string;
  nesting_depth: number;
  agent_name: string;
  subagent_count: number;
  requests: number;
  input_tokens: number;
  cache_read_tokens: number;
  output_tokens: number;
  total_tokens: number;
  cache_hit_rate_pct: number;
  estimated_cost_usd: number;
  primary_model: string;
  primary_model_variant?: string;
  primary_model_version?: string;
  first_ts: number;
  last_ts: number;
}

export interface RequestItem {
  conversation_id: string;
  session_title: string;
  project_name: string;
  account_email: string;
  step_index: number;
  created_at: string;
  created_ts: number;
  model: string;
  model_family: string;
  model_version?: string;
  model_variant?: string;
  input_tokens: number;
  cache_read_tokens: number;
  output_tokens: number;
  total_tokens: number;
  context_tokens: number;
  cache_hit_rate_pct: number;
  input_cost_usd: number;
  cache_read_cost_usd: number;
  output_cost_usd: number;
  estimated_cost_usd: number;
  pricing_source: string;
  tool_count: number;
  tools: string[];
  has_thinking: boolean;
  status: string;
  error_text: string;
}

export interface RequestsPage {
  total: number;
  page: number;
  page_size: number;
  items: RequestItem[];
}

export interface SessionDetail {
  session: SessionRow;
  children: SessionRow[];
  requests: RequestItem[];
}

export interface ToolRow {
  tool_name: string;
  calls: number;
  errors: number;
  error_rate_pct: number;
}

export interface ToolCallItem {
  conversation_id: string;
  step_index: number;
  tool_idx: number;
  created_ts: number;
  tool_name: string;
  is_error: boolean;
  args_preview: string;
  session_title: string;
  project_name: string;
  model: string;
  error_text: string;
}

export interface ModelPrice {
  input_per_million: number;
  cache_read_per_million: number;
  cache_write_per_million: number;
  output_per_million: number;
  long_context_threshold?: number | null;
  long_input_per_million?: number | null;
  long_cache_read_per_million?: number | null;
  long_output_per_million?: number | null;
  note?: string | null;
}

export interface PricingModelEntry {
  model: string;
  model_family: string;
  requests: number;
  total_tokens: number;
  resolved_source: string;
  matched_key: string;
  is_custom: boolean;
  price: ModelPrice | null;
}

export interface PricingOverview {
  synced_at: string;
  sync_source_url: string;
  synced_model_count: number;
  observed_models: PricingModelEntry[];
}

export interface FilterOptions {
  projects: string[];
  models: string[];
  accounts: string[];
}

export interface SyncReport {
  scanned_files: number;
  updated_files: number;
  new_requests: number;
  sessions_synced: number;
  quota_rows_added: number;
  duration_ms: number;
}

export interface QuotaBucketSnapshot {
  bucket_id: string;
  display_name: string;
  window: string;
  remaining_fraction: number;
  reset_time: string;
}

export interface QuotaGroupSnapshot {
  display_name: string;
  buckets: QuotaBucketSnapshot[];
}

export interface ModelQuotaSnapshot {
  name: string;
  display_name: string;
  category: string;
  is_image: boolean;
  remaining_fraction: number;
  reset_time: string;
  supports_images: boolean;
}

export interface LiveQuotaSnapshot {
  fetched_at: number;
  subscription_tier: string;
  raw_tier: string;
  project_id: string | null;
  groups: QuotaGroupSnapshot[];
  models: ModelQuotaSnapshot[];
  image_models: ModelQuotaSnapshot[];
  last_error: string | null;
  http_status: number | null;
}

export interface VaultAccount {
  id: string;
  email: string;
  name: string | null;
  alias: string | null;
  auto_warmup: boolean;
  is_active: boolean;
  created_at: number;
  last_used_at: number | null;
  token_expiry_ts: number;
  quota: LiveQuotaSnapshot | null;
}

export interface VaultQuotaSummary {
  total_accounts: number;
  active_email: string | null;
  active_alias: string | null;
  avg_gemini_pro_pct: number | null;
  avg_gemini_flash_pct: number | null;
  avg_claude_pct: number | null;
  avg_image_pct: number | null;
  recommended_id: string | null;
  recommended_email: string | null;
  recommended_alias: string | null;
  auto_warmup_count: number;
}

export interface VaultOverviewResponse {
  active_email: string | null;
  last_session_email: string | null;
  oauth_configured: boolean;
  accounts: VaultAccount[];
  summary: VaultQuotaSummary;
}

export interface StatuslineConfig {
  theme: string;
  bar_style: string;
  show_activity_line: boolean;
  show_cache_hit: boolean;
  show_quota_reset: boolean;
  show_git_ahead_behind: boolean;
  show_default_mode: boolean;
  show_sandbox_when_off: boolean;
  compact_model_name: boolean;
  show_model_variant: boolean;
  path_levels: number;
  context_warn_pct: number;
  context_crit_pct: number;
  quota_warn_pct: number;
  quota_crit_pct: number;
  tools_max_visible: number;
  agents_max_visible: number;
  git_timeout_ms: number;
  telemetry_enabled: boolean;
  show_account_badge: boolean;
  show_image_quota: boolean;
  show_server_badge: boolean;
  row1_modules: string[];
  row2_modules: string[];
  rows: string[][];
}

export interface StatuslineConfigResponse {
  config: StatuslineConfig;
  defaults: StatuslineConfig;
  config_path: string;
  config_exists: boolean;
  resolved_theme: string;
  agy_enabled: boolean | null;
  agy_command: string | null;
  settings_path: string;
  has_live_snapshot: boolean;
}

export interface PreviewSpan {
  text: string;
  fg?: string;
  bg?: string;
  bold: boolean;
  href?: string;
}

export interface StatuslinePreviewResponse {
  scenario: string;
  resolved_theme: string;
  terminal_width: number;
  used_live_snapshot: boolean;
  lines: PreviewSpan[][];
}

export interface WarmupEvent {
  account_id: string;
  email: string;
  model: string;
  triggered: boolean;
  message: string;
}

export type WarmupMode = "immediate" | "adaptive" | "scheduled";
export type ProfileConfidence = "high" | "medium" | "low" | "fallback";
export type GlobalWarmupState = "immediate" | "active" | "idle_paused";
export type AccountWarmupStatus =
  | "disabled"
  | "idle_paused"
  | "holding"
  | "ready"
  | "already_running"
  | "weekly_exhausted"
  | "error";

export interface WarmupConfig {
  version: number;
  mode: WarmupMode;
  lookback_days: number;
  day_boundary_hour: number;
  default_work_start_min: number;
  default_work_end_min: number;
  lead_minutes: number;
  adaptive_use_measured_burn: boolean;
  split_weekday_weekend: boolean;
  stagger_accounts: boolean;
  stagger_step_minutes: number | null;
  idle_pause_days: number;
  timezone_offset_minutes: number | null;
}

export interface DayBucketStats {
  sample_days: number;
  work_start_min: number;
  work_end_min: number;
}

export interface WorkProfile {
  lookback_days: number;
  total_active_days: number;
  weekday: DayBucketStats | null;
  weekend: DayBucketStats | null;
  all_days: DayBucketStats | null;
  weekday_confidence: ProfileConfidence;
  weekend_confidence: ProfileConfidence;
  measured_burn_minutes: number | null;
  clamped_burn_minutes: number | null;
  burn_episodes: number;
  effective_lead_minutes: number;
  last_activity_ts: number | null;
  idle_days: number | null;
  hourly_requests: number[];
}

export interface AccountWarmupPlan {
  account_id: string;
  email: string;
  alias: string | null;
  is_active: boolean;
  auto_warmup: boolean;
  slot: number | null;
  stagger_offset_minutes: number;
  status: AccountWarmupStatus;
  next_warmup_ts: number | null;
  expected_reset_ts: number | null;
  hold_start_ts: number | null;
  hold_until_ts: number | null;
  work_start_min: number;
  work_end_min: number;
  reason: string;
}

export interface WarmupPlan {
  evaluated_at: number;
  mode: WarmupMode;
  timezone_offset_minutes: number;
  global_state: GlobalWarmupState;
  profile: WorkProfile;
  accounts: AccountWarmupPlan[];
}

export interface WarmupConfigResponse {
  config: WarmupConfig;
  plan: WarmupPlan;
}

function buildQuery(params: Record<string, string | number | boolean | undefined | null>): string {
  const sp = new URLSearchParams();
  for (const [k, v] of Object.entries(params)) {
    if (v !== undefined && v !== null && String(v).trim() !== "") {
      sp.set(k, String(v));
    }
  }
  const s = sp.toString();
  return s ? `?${s}` : "";
}

export interface UpdateInfo {
  current_version: string;
  latest_version: string;
  tag: string;
  update_available: boolean;
}

export interface UpdateApplyResult {
  tag: string;
  updated: string[];
  restarting: boolean;
}

async function fetchJson<T>(url: string, init?: RequestInit): Promise<T> {
  const res = await fetch(url, init);
  if (!res.ok) {
    const text = await res.text();
    throw new Error(text || `HTTP ${res.status}`);
  }
  return res.json() as Promise<T>;
}

export type AgyBackupKind = "settings" | "rules" | "mcp" | "enablement";

export interface AgySettingsData {
  model?: string;
  modelProvider?: string;
  orchestrator?: { planner?: string; executor?: string };
  useG1Credits?: boolean;
  agentMode?: string;
  toolPermission?: string;
  artifactReviewPolicy?: string;
  enableTerminalSandbox?: boolean;
  allowNonWorkspaceAccess?: boolean;
  permissions?: { allow?: string[]; ask?: string[]; deny?: string[] };
  colorScheme?: string;
  lightColorScheme?: string;
  darkColorScheme?: string;
  altScreenMode?: string;
  showThinking?: boolean;
  runningLightSpeed?: string;
  usageIndicators?: string[];
  hideActiveItems?: boolean;
  notifications?: boolean;
  showTips?: boolean;
  showFeedbackSurvey?: boolean;
  editor?: string;
  editorMode?: string;
  vimInsertFirst?: boolean;
  copyOnSelect?: boolean;
  queuedMessages?: string;
  pickerGrouping?: string;
  clearScrollbackOnResize?: boolean;
  disableSlashCommands?: boolean;
  historySize?: number;
  useTerminalCursor?: boolean;
  agentViewOnStart?: boolean;
  sharedServer?: string;
}

export interface AgySettingsOptions {
  models: string[];
  color_schemes: string[];
  custom_themes: string[];
}

export interface AgySettingsResponse {
  settings: AgySettingsData;
  trusted_workspace_count: number;
  options?: AgySettingsOptions;
}

export interface AgyEnvVar {
  name: string;
  kind: "compact" | "count" | "flag" | "text";
  custom: boolean;
  max: number;
  description: string;
  value: string | null;
}

export interface AgyShellHook {
  file: string;
  exists: boolean;
  installed: boolean;
  has_wrapper: boolean;
}

export interface ContextBucketStat {
  label: string;
  lower_tokens: number;
  upper_tokens: number | null;
  requests: number;
  cache_hit_pct: number;
  avg_uncached_tokens: number;
  avg_output_tokens: number;
  req_error_pct: number;
  tool_error_pct: number;
  quota_windows: number;
  quota_reqs: number;
  quota_pct_per_req: number | null;
  hot_requests: number;
  hot_cache_hit_pct: number;
  median_hot_uncached_tokens: number;
  unexpected_cold_miss_pct: number;
  tool_calls: number;
}

export interface CompactStrategyOption {
  id: string;
  value: string;
  tokens: number;
  est_quota_delta_pct: number | null;
  est_compactions_30d: number | null;
  est_affected_sessions_pct: number | null;
}

export interface CompactWindowWarning {
  min_window_tokens: number;
  max_window_tokens: number;
  small_window_share_pct: number;
  small_window_models: string[];
  suggested_percent: string;
}

export interface CompactAutoTuneConfig {
  enabled: boolean;
  strategy: string;
  last_run_ts: number | null;
  last_applied_value: string | null;
  last_applied_ts: number | null;
  last_reason: string | null;
}

export interface CompactAnalysis {
  window_days: number;
  current_override: string | null;
  primary_model: string | null;
  quota_pool: string | null;
  total_sessions: number;
  subagent_sessions_excluded: number;
  detected_compactions: number;
  total_requests: number;
  quota_samples: number;
  peak_p50: number;
  peak_p75: number;
  peak_p80: number;
  peak_p90: number;
  peak_p95: number;
  peak_max: number;
  quota_knee_tokens: number | null;
  quality_knee_tokens: number | null;
  quality_knee_reason: string | null;
  hysteresis_tokens: number;
  effective_window_tokens: number;
  window_warning: CompactWindowWarning | null;
  confidence: string;
  recommended_value: string;
  recommended_tokens: number;
  strategies: CompactStrategyOption[];
  buckets: ContextBucketStat[];
  auto_tune: CompactAutoTuneConfig;
}

export interface AgyRules {
  exists: boolean;
  content: string;
  bytes: number;
  est_tokens: number;
}

export interface AgyMcpServer {
  name: string;
  source: string;
  editable: boolean;
  enabled: boolean;
  transport: "stdio" | "http";
  command: string | null;
  args: string[];
  url: string | null;
  env: Record<string, string>;
  command_found: boolean | null;
  description: string | null;
  tool_count: number;
}

export interface AgyMcpUpsert {
  command?: string | null;
  args?: string[];
  url?: string | null;
  env?: Record<string, string>;
}

export interface AgySkill {
  name: string;
  description: string;
  source: string;
  path: string;
  editable: boolean;
  is_symlink: boolean;
  bytes: number;
  desc_tokens: number;
}

export interface AgyPlugin {
  name: string;
  version: string | null;
  description: string | null;
  skills: number;
  rules: number;
  has_mcp: boolean;
  has_hooks: boolean;
}

export interface AgyBackup {
  file: string;
  ts_ms: number;
  bytes: number;
}

function jsonInit(method: string, body: unknown): RequestInit {
  return {
    method,
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  };
}

export interface QuotaPoint {
  ts: number;
  account_email: string;
  pool: string;
  remaining_fraction: number;
  reset_time: string;
  reset_in_seconds: number;
  model: string;
  plan_tier: string;
}

export interface QuotaPoolLatest {
  account_email: string;
  pool: string;
  remaining_fraction: number;
  reset_time: string;
  reset_in_seconds: number;
  updated_ts: number;
  burn_rate_per_hour_pct: number | null;
  eta_empty_hours: number | null;
}

export interface QuotaPoolCycleStats {
  account_email: string;
  pool: string;
  completed_cycles: number;
  last_reset_ts: number | null;
  last_wasted_pct: number | null;
  avg_wasted_pct: number | null;
  avg_utilization_pct: number | null;
}

export interface QuotaOverview {
  latest: QuotaPoolLatest[];
  history: QuotaPoint[];
  cycles: QuotaPoolCycleStats[];
}

export const api = {
  updateCheck: () => fetchJson<UpdateInfo>("/api/update/check"),
  updateApply: () => fetchJson<UpdateApplyResult>("/api/update/apply", { method: "POST" }),
  health: () => fetchJson<{ ok: boolean; version: string }>("/api/health"),
  sync: () => fetchJson<SyncReport>("/api/sync", { method: "POST" }),
  filters: () => fetchJson<FilterOptions>("/api/filters"),
  summary: (f: FilterState) => fetchJson<SummaryStats>(`/api/summary${buildQuery({ ...f })}`),
  timeseries: (f: FilterState, granularity: "day" | "hour") =>
    fetchJson<TimeSeriesPoint[]>(`/api/timeseries${buildQuery({ ...f, granularity })}`),
  models: (f: FilterState) => fetchJson<ModelRow[]>(`/api/models${buildQuery({ ...f })}`),
  projects: (f: FilterState) => fetchJson<ProjectRow[]>(`/api/projects${buildQuery({ ...f })}`),
  accounts: (f: FilterState) => fetchJson<AccountRow[]>(`/api/accounts${buildQuery({ ...f })}`),
  quota: (hours = 168, account?: string) =>
    fetchJson<QuotaOverview>(`/api/quota${buildQuery({ hours, account })}`),
  sessions: (f: FilterState, includeSubagents: boolean, sort: string, limit = 120) =>
    fetchJson<SessionRow[]>(
      `/api/sessions${buildQuery({ ...f, include_subagents: includeSubagents, sort, limit })}`
    ),
  sessionDetail: (id: string) => fetchJson<SessionDetail>(`/api/sessions/${encodeURIComponent(id)}`),
  requests: (
    f: FilterState,
    opts: { page: number; pageSize: number; search?: string; status?: string; sort?: string }
  ) =>
    fetchJson<RequestsPage>(
      `/api/requests${buildQuery({
        ...f,
        page: opts.page,
        page_size: opts.pageSize,
        search: opts.search,
        status: opts.status,
        sort: opts.sort,
      })}`
    ),
  tools: (f: FilterState, limit = 30) => fetchJson<ToolRow[]>(`/api/tools${buildQuery({ ...f, limit })}`),
  toolCalls: (
    f: FilterState,
    opts: { tool: string; onlyErrors?: boolean; limit?: number }
  ) =>
    fetchJson<ToolCallItem[]>(
      `/api/tools/calls${buildQuery({
        ...f,
        tool: opts.tool,
        only_errors: opts.onlyErrors ? true : undefined,
        limit: opts.limit ?? 40,
      })}`
    ),
  pricing: () => fetchJson<PricingOverview>("/api/pricing"),
  syncPricing: () =>
    fetchJson<{ synced_at: string; source_url: string; model_count: number }>("/api/pricing/sync", {
      method: "POST",
    }),
  setCustomPrice: (model: string, price: ModelPrice) =>
    fetchJson<{ ok: boolean }>("/api/pricing/custom", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ model, price }),
    }),
  deleteCustomPrice: (model: string) =>
    fetchJson<{ ok: boolean; removed: boolean }>(`/api/pricing/custom/${encodeURIComponent(model)}`, {
      method: "DELETE",
    }),
  vaultAccounts: () => fetchJson<VaultOverviewResponse>("/api/vault/accounts"),
  vaultImport: (alias?: string) =>
    fetchJson<{ ok: boolean; id: string; email: string; alias: string | null }>("/api/vault/import", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ alias: alias?.trim() || null }),
    }),
  vaultOAuthStart: (alias?: string) =>
    fetchJson<{ ok: boolean; auth_url: string; state: string }>("/api/vault/oauth/start", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ alias: alias?.trim() || null }),
    }),
  vaultOAuthCallback: (callbackUrl: string, alias?: string) =>
    fetchJson<{ ok: boolean; id: string; email: string; alias: string | null }>(
      "/api/vault/oauth/callback",
      {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ callback_url: callbackUrl.trim(), alias: alias?.trim() || null }),
      }
    ),
  vaultSwitch: (account: string) =>
    fetchJson<{ ok: boolean; id: string; email: string; alias: string | null }>("/api/vault/switch", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ account }),
    }),
  vaultRefresh: (account?: string) =>
    fetchJson<{ ok: boolean; outcomes: Array<{ account_id: string; email: string; ok: boolean; error: string | null }> }>(
      "/api/vault/refresh",
      {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ account: account || null }),
      }
    ),
  vaultPatch: (id: string, patch: { alias?: string | null; auto_warmup?: boolean }) =>
    fetchJson<{ ok: boolean }>(`/api/vault/accounts/${encodeURIComponent(id)}`, {
      method: "PATCH",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(patch),
    }),
  vaultDelete: (id: string) =>
    fetchJson<{ ok: boolean }>(`/api/vault/accounts/${encodeURIComponent(id)}`, {
      method: "DELETE",
    }),
  vaultWarmup: (respectSchedule?: boolean) =>
    fetchJson<{ ok: boolean; events: WarmupEvent[] }>("/api/vault/warmup", {
      method: "POST",
      ...(respectSchedule !== undefined
        ? {
            headers: { "Content-Type": "application/json" },
            body: JSON.stringify({ respect_schedule: respectSchedule }),
          }
        : {}),
    }),
  vaultWarmupConfig: () => fetchJson<WarmupConfigResponse>("/api/vault/warmup/config"),
  saveVaultWarmupConfig: (config: WarmupConfig) =>
    fetchJson<WarmupConfigResponse>("/api/vault/warmup/config", {
      method: "PUT",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(config),
    }),
  statuslineConfig: () => fetchJson<StatuslineConfigResponse>("/api/statusline/config"),
  saveStatuslineConfig: (config: StatuslineConfig, agyEnabled?: boolean | null) =>
    fetchJson<StatuslineConfigResponse>("/api/statusline/config", {
      method: "PUT",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        config,
        ...(agyEnabled === undefined || agyEnabled === null ? {} : { agy_enabled: agyEnabled }),
      }),
    }),
  resetStatuslineConfig: () =>
    fetchJson<StatuslineConfigResponse>("/api/statusline/reset", {
      method: "POST",
    }),
  agySettings: () => fetchJson<AgySettingsResponse>("/api/agyconfig/settings"),
  agyPatchSettings: (patch: Record<string, unknown>) =>
    fetchJson<AgySettingsResponse>("/api/agyconfig/settings", jsonInit("PATCH", patch)),
  agySettingsRaw: () => fetchJson<{ content: string }>("/api/agyconfig/settings/raw"),
  agyPutSettingsRaw: (content: string) =>
    fetchJson<{ content: string }>("/api/agyconfig/settings/raw", jsonInit("PUT", { content })),
  agyEnv: () => fetchJson<AgyEnvVar[]>("/api/agyconfig/env"),
  agyPutEnv: (patch: Record<string, string | null>) =>
    fetchJson<AgyEnvVar[]>("/api/agyconfig/env", jsonInit("PUT", patch)),
  agyCompactAnalysis: () => fetchJson<CompactAnalysis>("/api/agyconfig/compact/analysis"),
  agyCompactApply: (strategy: string) =>
    fetchJson<CompactAnalysis>("/api/agyconfig/compact/apply", jsonInit("POST", { strategy })),
  agyCompactAutoTune: (enabled: boolean, strategy?: string) =>
    fetchJson<CompactAnalysis>(
      "/api/agyconfig/compact/autotune",
      jsonInit("PUT", strategy === undefined ? { enabled } : { enabled, strategy })
    ),
  agyShell: () => fetchJson<AgyShellHook[]>("/api/agyconfig/shell"),
  agySetShell: (install: boolean) =>
    fetchJson<AgyShellHook[]>("/api/agyconfig/shell", jsonInit("POST", { install })),
  agyRules: () => fetchJson<AgyRules>("/api/agyconfig/rules"),
  agyPutRules: (content: string) =>
    fetchJson<AgyRules>("/api/agyconfig/rules", jsonInit("PUT", { content })),
  agyMcp: () => fetchJson<AgyMcpServer[]>("/api/agyconfig/mcp"),
  agyPutMcp: (name: string, body: AgyMcpUpsert) =>
    fetchJson<AgyMcpServer[]>(`/api/agyconfig/mcp/${encodeURIComponent(name)}`, jsonInit("PUT", body)),
  agyDeleteMcp: (name: string) =>
    fetchJson<AgyMcpServer[]>(`/api/agyconfig/mcp/${encodeURIComponent(name)}`, { method: "DELETE" }),
  agySetMcpEnabled: (name: string, enabled: boolean) =>
    fetchJson<AgyMcpServer[]>(
      `/api/agyconfig/mcp/${encodeURIComponent(name)}/enabled`,
      jsonInit("PUT", { enabled })
    ),
  agySkills: () => fetchJson<AgySkill[]>("/api/agyconfig/skills"),
  agySkillContent: (path: string) =>
    fetchJson<{ content: string }>(`/api/agyconfig/skill?path=${encodeURIComponent(path)}`),
  agyPutSkill: (name: string, content: string) =>
    fetchJson<AgySkill[]>(`/api/agyconfig/skills/${encodeURIComponent(name)}`, jsonInit("PUT", { content })),
  agyDeleteSkill: (name: string) =>
    fetchJson<AgySkill[]>(`/api/agyconfig/skills/${encodeURIComponent(name)}`, { method: "DELETE" }),
  agyPlugins: () => fetchJson<AgyPlugin[]>("/api/agyconfig/plugins"),
  agyBackups: (kind: AgyBackupKind) =>
    fetchJson<AgyBackup[]>(`/api/agyconfig/backups?kind=${kind}`),
  agyRestoreBackup: (kind: AgyBackupKind, file: string) =>
    fetchJson<{ ok: boolean }>("/api/agyconfig/backups/restore", jsonInit("POST", { kind, file })),
  advisorDigest: (params?: { conversation_id?: string; days?: number }) => {
    const qs = new URLSearchParams();
    if (params?.conversation_id) qs.set("conversation_id", params.conversation_id);
    if (params?.days) qs.set("days", String(params.days));
    const suffix = qs.toString();
    return fetchJson<AdvisorDigest>(`/api/advisor/digest${suffix ? `?${suffix}` : ""}`);
  },
  advisorStatus: () => fetchJson<AdvisorRuntimeStatus>("/api/advisor/status"),
  advisorReport: (id: string) =>
    fetchJson<AdvisorReport>(`/api/advisor/reports/${encodeURIComponent(id)}`),
  advisorAnalyze: (body: {
    conversation_id?: string;
    days?: number;
    effort?: "low" | "medium" | "high";
    model?: string;
    authorized: boolean;
  }) => fetchJson<{ started: boolean; scope: string }>("/api/advisor/analyze", jsonInit("POST", body)),
  advisorCancel: () =>
    fetchJson<{ cancelled: boolean }>("/api/advisor/cancel", jsonInit("POST", {})),
  previewStatusline: (config: StatuslineConfig, scenario: string, terminalWidth?: number) =>
    fetchJson<StatuslinePreviewResponse>("/api/statusline/preview", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        config,
        scenario,
        terminal_width: terminalWidth,
      }),
    }),
};

export interface AdvisorScope {
  kind: "global" | "session_tree";
  days: number;
  root_conversation_id: string | null;
  title: string | null;
  project_name: string | null;
  earliest_request_ts?: number | null;
}

export interface AdvisorOverviewMetrics {
  root_sessions: number;
  subagent_sessions: number;
  requests: number;
  input_tokens: number;
  cache_read_tokens: number;
  output_tokens: number;
  total_tokens: number;
  cache_hit_rate_pct: number;
  high_water_requests: number;
  high_water_tokens_pct: number;
  first_turn_prefix_median: number;
  first_turn_prefix_p90: number;
}

export interface AdvisorVariantRow {
  model_family: string;
  model_variant: string;
  requests: number;
  subagent_requests?: number;
  recent_7d_requests?: number;
  input_tokens: number;
  cache_read_tokens: number;
  output_tokens: number;
  avg_output_tokens: number;
  total_tokens: number;
  share_pct: number;
}

export interface AdvisorSessionTreeHotspot {
  root_conversation_id: string;
  title: string;
  project_name: string;
  subagent_count: number;
  requests: number;
  root_tokens: number;
  subagent_tokens: number;
  output_tokens: number;
  total_tokens: number;
  cache_hit_rate_pct: number;
}

export interface AdvisorPhaseBlock {
  label: string;
  role: string;
  model_variant: string;
  requests: number;
  input_tokens: number;
  cache_read_tokens: number;
  output_tokens: number;
  total_tokens: number;
  quota_5h_drop_pct: number | null;
}

export interface AdvisorSubagentHotspot {
  conversation_id: string;
  agent_name: string;
  model_variant: string;
  requests: number;
  input_tokens: number;
  output_tokens: number;
  total_tokens: number;
  avg_tools_per_turn?: number;
  single_tool_turns?: number;
}

export interface AdvisorCacheWaste {
  total_cold_misses: number;
  idle_gap_misses: number;
  overnight_resume_misses: number;
  model_switch_misses: number;
  short_gap_misses?: number;
  short_gap_wasted_tokens?: number;
  wasted_input_tokens: number;
  share_of_input_pct: number;
  top_samples: {
    conversation_id: string;
    step_index: number;
    reason: string;
    gap_secs: number;
    input_tokens: number;
  }[];
}

export interface AdvisorMcpRow {
  name: string;
  enabled: boolean;
  tool_count: number;
  call_count: number;
  error_count: number;
  idle_enabled: boolean;
}

export interface AdvisorRepeatedRead {
  path: string;
  read_count: number;
  distinct_conversations: number;
  avg_line_span: number | null;
  root_reads?: number;
  subagent_reads?: number;
  distinct_subagents?: number;
}

export interface AdvisorToolError {
  tool_name: string;
  total_calls: number;
  error_count: number;
  error_rate_pct: number;
}

export interface AdvisorFinding {
  id: string;
  severity: "high" | "medium" | "low" | string;
  category: string;
  title: string;
  detail: string;
  metric: string;
  action_hint: string | null;
}

export interface AdvisorDigest {
  generated_at: number;
  scope: AdvisorScope;
  overview: AdvisorOverviewMetrics;
  variant_efficiency: AdvisorVariantRow[];
  session_trees: AdvisorSessionTreeHotspot[];
  phase_blocks: AdvisorPhaseBlock[];
  top_subagents: AdvisorSubagentHotspot[];
  cache_waste: AdvisorCacheWaste;
  mcp_utilization: AdvisorMcpRow[];
  repeated_reads: AdvisorRepeatedRead[];
  tool_errors: AdvisorToolError[];
  config: {
    rules: {
      exists: boolean;
      bytes: number;
      est_tokens: number;
      sections: { heading: string; bytes: number; est_tokens: number }[];
    };
    enabled_mcp_count: number;
    idle_mcp_count: number;
    enabled_mcp_tool_count: number;
    idle_mcp_tool_count: number;
    skills_count: number;
    skills_desc_tokens_total: number;
    editable_skills_count?: number;
    editable_skills_desc_tokens?: number;
    top_skills: {
      name: string;
      source?: string;
      editable?: boolean;
      bytes: number;
      desc_tokens: number;
    }[];
    plugins_count: number;
    context_mode_max_read_bytes: number | null;
    context_mode_source_max_bytes?: number | null;
    context_mode_updated_ts?: number | null;
    compact: {
      current_tokens: number | null;
      recommended_balanced: number;
      active_strategy?: string | null;
      auto_tune_enabled: boolean;
      last_applied_ts?: number | null;
      quota_knee_tokens: number | null;
      window_warning_count: number;
      strategies?: {
        id: string;
        tokens: number;
        est_quota_delta_pct?: number | null;
        est_compactions_30d?: number | null;
        est_affected_sessions_pct?: number | null;
      }[];
    } | null;
  };
  findings: AdvisorFinding[];
  budget: {
    serialized_bytes: number;
    max_bytes: number;
    est_tokens: number;
    truncated: boolean;
    omitted_items: number;
  };
}

export interface AdvisorRootCause {
  title: string;
  severity: "high" | "medium" | "low" | string;
  impact: string;
  evidence: string;
}

export interface AdvisorRecommendation {
  title: string;
  priority: number;
  category: string;
  expected_gain: string;
  detail: string;
  action_type: "disable_mcp" | "apply_compact" | "copy_prompt" | "manual" | string;
  action_target: string | null;
  copy_prompt: string | null;
}

export interface AdvisorAiResult {
  headline: string;
  estimated_savings_pct: string;
  root_causes: AdvisorRootCause[];
  recommendations: AdvisorRecommendation[];
  markdown_report: string;
}

export interface AdvisorReport {
  id: string;
  created_at: number;
  duration_ms: number;
  effort: string;
  model: string | null;
  digest_bytes: number;
  digest_est_tokens: number;
  scope: AdvisorScope;
  result: AdvisorAiResult;
}

export interface AdvisorReportMeta {
  id: string;
  created_at: number;
  duration_ms: number;
  effort: string;
  model: string | null;
  scope: AdvisorScope;
  headline: string;
  estimated_savings_pct: string;
}

export interface AdvisorRuntimeStatus {
  agy_available: boolean;
  agy_path: string | null;
  running: boolean;
  running_scope: string | null;
  started_at: number | null;
  last_error: string | null;
  latest_report: AdvisorReport | null;
  history: AdvisorReportMeta[];
}

export function fmtTokens(n: number): string {
  if (n >= 1_000_000_000) return `${(n / 1_000_000_000).toFixed(2)}B`;
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(2)}M`;
  if (n >= 1_000) return `${(n / 1_000).toFixed(1)}K`;
  return String(n);
}

export function fmtUsd(v: number): string {
  if (v === 0) return "$0.00";
  if (v < 0.01) return `$${v.toFixed(4)}`;
  return `$${v.toFixed(2)}`;
}

export function fmtTime(ts: number): string {
  if (!ts) return "-";
  const d = new Date(ts * 1000);
  return d.toLocaleString("zh-CN", {
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
  });
}

export function fmtRelativeTs(ts?: number | null): string {
  if (!ts) return "从未同步";
  const diff = Math.max(0, Math.floor(Date.now() / 1000) - ts);
  if (diff < 15) return "刚刚";
  if (diff < 60) return `${diff} 秒前`;
  if (diff < 3600) return `${Math.floor(diff / 60)} 分钟前`;
  if (diff < 86400) return `${Math.floor(diff / 3600)} 小时前`;
  return `${Math.floor(diff / 86400)} 天前`;
}
