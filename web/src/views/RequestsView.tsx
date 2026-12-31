import { useEffect, useState } from "react";
import { ChevronLeft, ChevronRight, Download, ExternalLink, Search, Wrench, X } from "lucide-react";
import {
  FilterState,
  RequestItem,
  RequestsPage,
  api,
  fmtTime,
  fmtTokens,
  fmtUsd,
} from "../api";
import { VariantBadge } from "../components/VariantBadge";
import { downloadText, toCsv } from "../lib/csv";

interface RequestsViewProps {
  filter: FilterState;
  refreshKey: number;
  onInspectSession: (conversationId: string) => void;
  onFilterChange: (patch: Partial<FilterState>) => void;
}

export function RequestsView({ filter, refreshKey, onInspectSession, onFilterChange }: RequestsViewProps) {
  const [page, setPage] = useState(1);
  const [search, setSearch] = useState("");
  const [debouncedSearch, setDebouncedSearch] = useState("");
  const [status, setStatus] = useState("");
  const [sort, setSort] = useState("recent");
  const [data, setData] = useState<RequestsPage | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");
  const [selected, setSelected] = useState<RequestItem | null>(null);

  useEffect(() => {
    const t = setTimeout(() => {
      setDebouncedSearch(search);
      setPage(1);
    }, 250);
    return () => clearTimeout(t);
  }, [search]);

  useEffect(() => {
    setPage(1);
  }, [filter.range, filter.project, filter.model, filter.account, status, sort]);

  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    api
      .requests(filter, { page, pageSize: 30, search: debouncedSearch, status, sort })
      .then((res) => {
        if (cancelled) return;
        setData(res);
        setError("");
      })
      .catch((e: unknown) => {
        if (!cancelled) setError(e instanceof Error ? e.message : String(e));
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [filter, page, debouncedSearch, status, sort, refreshKey]);

  const exportCurrentPage = () => {
    if (!data) return;
    const csv = toCsv(
      ["time", "conversation_id", "step", "project", "session", "model", "input_tokens", "cache_read_tokens", "output_tokens", "estimated_cost_usd", "tools"],
      data.items.map((i) => [
        fmtTime(i.created_ts),
        i.conversation_id,
        i.step_index,
        i.project_name,
        i.session_title,
        i.model,
        i.input_tokens,
        i.cache_read_tokens,
        i.output_tokens,
        i.estimated_cost_usd,
        i.tools.join(";"),
      ])
    );
    downloadText(`agy-requests-page-${page}.csv`, csv, "text/csv");
  };

  const totalPages = data ? Math.max(1, Math.ceil(data.total / data.page_size)) : 1;

  return (
    <div className="space-y-5">
      <div className="card flex flex-wrap items-center justify-between gap-3 px-4 py-3">
        <div className="relative min-w-[240px] flex-1">
          <Search className="pointer-events-none absolute left-3 top-1/2 h-4 w-4 -translate-y-1/2 text-gray-400" />
          <input
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            placeholder="搜索会话标题、模型、工具名或会话 ID..."
            className="h-9 w-full rounded-lg border border-gray-200 bg-gray-50/70 pl-9 pr-3 text-sm outline-none transition focus:border-blue-500 focus:bg-white dark:border-white/10 dark:bg-white/[0.03] dark:focus:bg-[#0d0f12]"
          />
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <div className="inline-flex rounded-lg bg-gray-100 p-1 dark:bg-white/[0.06]">
            {[
              ["", "全部"],
              ["DONE", "成功"],
              ["ERROR", "异常"],
            ].map(([v, label]) => (
              <button
                key={v}
                onClick={() => setStatus(v)}
                className={`rounded-md px-3 py-1 text-xs font-medium transition ${
                  status === v
                    ? "bg-white text-gray-900 shadow-xs dark:bg-white/15 dark:text-white"
                    : "text-gray-600 dark:text-gray-400"
                }`}
              >
                {label}
              </button>
            ))}
          </div>
          <select
            value={sort}
            onChange={(e) => setSort(e.target.value)}
            className="h-9 rounded-lg border border-gray-200 bg-white px-3 text-xs font-medium text-gray-700 outline-none focus:border-blue-500 dark:border-white/10 dark:bg-[#1e222b] dark:text-gray-200"
          >
            <option value="recent">按时间最新</option>
            <option value="tokens_desc">按 Token 最高</option>
            <option value="oldest">按时间最早</option>
          </select>
          <button
            onClick={exportCurrentPage}
            disabled={!data || data.items.length === 0}
            className="inline-flex h-9 items-center gap-1.5 rounded-lg border border-gray-200 bg-white px-3 text-xs font-medium text-gray-700 transition hover:bg-gray-50 disabled:opacity-40 dark:border-white/10 dark:bg-white/[0.04] dark:text-gray-200"
            title="导出当前页为 CSV"
          >
            <Download className="h-3.5 w-3.5" />
            导出本页
          </button>
        </div>
      </div>

      {error && (
        <div
          role="alert"
          className="rounded-xl border border-rose-200 bg-rose-50 px-4 py-3 text-sm text-rose-700 dark:border-rose-400/30 dark:bg-rose-500/10 dark:text-rose-300"
        >
          请求记录加载失败：{error}
        </div>
      )}

      <div className="card overflow-hidden">
        <div className="overflow-x-auto">
          <table className="w-full text-left text-sm">
            <thead>
              <tr className="border-b border-gray-200 bg-gray-50 text-xs font-medium text-gray-500 dark:border-white/[0.08] dark:bg-white/[0.03] dark:text-gray-400">
                <th className="py-2.5 pl-3.5 pr-2.5">时间 / Step</th>
                <th className="px-2.5 py-2.5">项目 &amp; 会话</th>
                <th className="px-2.5 py-2.5">模型</th>
                <th className="px-2.5 py-2.5 text-right">新增输入</th>
                <th className="px-2.5 py-2.5 text-right">缓存命中</th>
                <th className="px-2.5 py-2.5 text-right">输出</th>
                <th className="px-2.5 py-2.5 text-right">估算费用</th>
                <th className="py-2.5 pl-2.5 pr-3.5">工具</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-gray-100 dark:divide-white/[0.06]">
              {loading && !data ? (
                <tr>
                  <td colSpan={8} className="px-4 py-12 text-center text-sm text-gray-400">
                    加载请求记录中...
                  </td>
                </tr>
              ) : !data || data.items.length === 0 ? (
                <tr>
                  <td colSpan={8} className="px-4 py-12 text-center text-sm text-gray-400">
                    当前筛选条件下无请求记录
                  </td>
                </tr>
              ) : (
                data.items.map((item) => (
                  <tr
                    key={`${item.conversation_id}-${item.step_index}`}
                    onClick={() => setSelected(item)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") setSelected(item);
                    }}
                    tabIndex={0}
                    className="cursor-pointer transition-colors hover:bg-gray-50/80 dark:hover:bg-white/[0.03]"
                  >
                    <td className="whitespace-nowrap py-2.5 pl-3.5 pr-2.5 font-mono text-xs tabular-nums">
                      <div className="text-gray-800 dark:text-gray-200">
                        {fmtTime(item.created_ts)}
                      </div>
                      <div className="text-[11px] text-gray-400">#{item.step_index}</div>
                    </td>
                    <td className="max-w-[200px] px-2.5 py-2.5">
                      <div className="truncate text-[13px] font-medium text-gray-900 dark:text-gray-100">
                        {item.session_title}
                      </div>
                      <button
                        onClick={(e) => {
                          e.stopPropagation();
                          onFilterChange({ project: item.project_name });
                        }}
                        title="只看该项目"
                        className="block max-w-full truncate text-left text-xs text-gray-500 hover:text-blue-600 hover:underline dark:text-gray-400 dark:hover:text-blue-300"
                      >
                        {item.project_name}
                      </button>
                    </td>
                    <td className="whitespace-nowrap px-2.5 py-2.5 font-mono text-xs text-gray-700 dark:text-gray-300">
                      <div className="inline-flex items-center gap-1">
                        <button
                          onClick={(e) => {
                            e.stopPropagation();
                            onFilterChange({ model: item.model });
                          }}
                          title="只看该模型"
                          className="hover:text-blue-600 hover:underline dark:hover:text-blue-300"
                        >
                          {item.model}
                        </button>
                        {item.model_variant && (
                          <VariantBadge
                            variant={item.model_variant}
                            modelVersion={item.model_version}
                          />
                        )}
                      </div>
                    </td>
                    <td className="whitespace-nowrap px-2.5 py-2.5 text-right font-mono text-xs tabular-nums text-blue-600 dark:text-blue-400">
                      {fmtTokens(item.input_tokens)}
                    </td>
                    <td className="whitespace-nowrap px-2.5 py-2.5 text-right font-mono text-xs tabular-nums">
                      <span className="text-emerald-600 dark:text-emerald-400">
                        {fmtTokens(item.cache_read_tokens)}
                      </span>
                      <span className="ml-1 text-[11px] text-gray-400">
                        {item.cache_hit_rate_pct.toFixed(0)}%
                      </span>
                    </td>
                    <td className="whitespace-nowrap px-2.5 py-2.5 text-right font-mono text-xs tabular-nums text-amber-600 dark:text-amber-400">
                      {fmtTokens(item.output_tokens)}
                    </td>
                    <td className="whitespace-nowrap px-2.5 py-2.5 text-right font-mono text-xs font-semibold tabular-nums text-gray-900 dark:text-gray-100">
                      {fmtUsd(item.estimated_cost_usd)}
                    </td>
                    <td className="max-w-[145px] py-2.5 pl-2.5 pr-3.5">
                      {item.tools.length === 0 ? (
                        <span className="text-gray-400">—</span>
                      ) : (
                        <div className="flex flex-wrap gap-1">
                          {item.tools.slice(0, 2).map((t, i) => (
                            <span
                              key={`${t}-${i}`}
                              className="max-w-[120px] truncate rounded bg-gray-100 px-1.5 py-0.5 font-mono text-[11px] text-gray-600 dark:bg-white/[0.08] dark:text-gray-300"
                            >
                              {t}
                            </span>
                          ))}
                          {item.tools.length > 2 && (
                            <span className="font-mono text-[11px] text-gray-400">
                              +{item.tools.length - 2}
                            </span>
                          )}
                        </div>
                      )}
                    </td>
                  </tr>
                ))
              )}
            </tbody>
          </table>
        </div>

        <div className="flex items-center justify-between border-t border-gray-200 px-4 py-3 text-xs text-gray-500 dark:border-white/[0.08] dark:text-gray-400">
          <span className="font-mono tabular-nums">
            共 {(data?.total ?? 0).toLocaleString()} 条请求 · 第 {page} / {totalPages} 页
          </span>
          <div className="flex items-center gap-2">
            <button
              disabled={page <= 1}
              onClick={() => setPage((p) => Math.max(1, p - 1))}
              className="inline-flex h-8 items-center gap-1 rounded-lg border border-gray-200 px-3 text-xs font-medium transition hover:bg-gray-50 disabled:opacity-40 dark:border-white/10 dark:hover:bg-white/[0.05]"
            >
              <ChevronLeft className="h-4 w-4" /> 上一页
            </button>
            <button
              disabled={page >= totalPages}
              onClick={() => setPage((p) => Math.min(totalPages, p + 1))}
              className="inline-flex h-8 items-center gap-1 rounded-lg border border-gray-200 px-3 text-xs font-medium transition hover:bg-gray-50 disabled:opacity-40 dark:border-white/10 dark:hover:bg-white/[0.05]"
            >
              下一页 <ChevronRight className="h-4 w-4" />
            </button>
          </div>
        </div>
      </div>

      {selected && (
        <div
          className="fixed inset-0 z-50 flex justify-end bg-black/45 backdrop-blur-xs"
          onClick={() => setSelected(null)}
        >
          <div
            className="h-full w-full max-w-md overflow-y-auto bg-white p-6 shadow-2xl dark:bg-[#161920]"
            onClick={(e) => e.stopPropagation()}
          >
            <div className="flex items-start justify-between gap-3 border-b border-gray-100 pb-4 dark:border-white/[0.08]">
              <div>
                <span className="rounded-md bg-blue-50 px-2 py-0.5 font-mono text-xs font-medium text-blue-700 dark:bg-blue-500/15 dark:text-blue-300">
                  Step #{selected.step_index} · {selected.status || "DONE"}
                </span>
                <h3 className="mt-2 text-base font-semibold">{selected.session_title}</h3>
                <p className="mt-0.5 text-xs text-gray-500">
                  {selected.project_name} · {fmtTime(selected.created_ts)}
                </p>
              </div>
              <button
                onClick={() => setSelected(null)}
                className="rounded-lg p-1.5 text-gray-400 hover:bg-gray-100 dark:hover:bg-white/10"
              >
                <X className="h-4 w-4" />
              </button>
            </div>

            <div className="mt-5 grid grid-cols-2 gap-3 font-mono tabular-nums">
              <div className="card-muted p-3.5">
                <div className="font-sans text-xs text-gray-500">新增输入 Token</div>
                <div className="mt-1 text-lg font-bold text-blue-600 dark:text-blue-400">
                  {selected.input_tokens.toLocaleString()}
                </div>
                <div className="text-xs text-gray-400">{fmtUsd(selected.input_cost_usd)}</div>
              </div>
              <div className="card-muted p-3.5">
                <div className="font-sans text-xs text-gray-500">缓存命中 Token</div>
                <div className="mt-1 text-lg font-bold text-emerald-600 dark:text-emerald-400">
                  {selected.cache_read_tokens.toLocaleString()}
                </div>
                <div className="text-xs text-gray-400">
                  {selected.cache_hit_rate_pct.toFixed(1)}% · {fmtUsd(selected.cache_read_cost_usd)}
                </div>
              </div>
              <div className="card-muted p-3.5">
                <div className="font-sans text-xs text-gray-500">输出 Token</div>
                <div className="mt-1 text-lg font-bold text-amber-600 dark:text-amber-400">
                  {selected.output_tokens.toLocaleString()}
                </div>
                <div className="text-xs text-gray-400">{fmtUsd(selected.output_cost_usd)}</div>
              </div>
              <div className="card-muted p-3.5">
                <div className="font-sans text-xs text-gray-500">单次估算费用</div>
                <div className="mt-1 text-lg font-bold text-gray-900 dark:text-gray-100">
                  {fmtUsd(selected.estimated_cost_usd)}
                </div>
                <div className="text-xs text-gray-400">{selected.pricing_source}</div>
              </div>
            </div>

            <div className="mt-5 divide-y divide-gray-100 rounded-xl border border-gray-200 text-xs dark:divide-white/[0.06] dark:border-white/[0.08]">
              <div className="flex justify-between px-4 py-2.5">
                <span className="text-gray-500">模型</span>
                <span className="font-mono font-medium">{selected.model}</span>
              </div>
              <div className="flex justify-between px-4 py-2.5">
                <span className="text-gray-500">上下文总长度</span>
                <span className="font-mono tabular-nums">
                  {selected.context_tokens.toLocaleString()} tokens
                </span>
              </div>
              <div className="flex justify-between px-4 py-2.5">
                <span className="text-gray-500">归属账号</span>
                <span className="font-mono">{selected.account_email}</span>
              </div>
              <div className="flex justify-between px-4 py-2.5">
                <span className="text-gray-500">会话 ID</span>
                <span className="font-mono">{selected.conversation_id}</span>
              </div>
            </div>

            {selected.tools.length > 0 && (
              <div className="mt-5">
                <div className="mb-2 flex items-center gap-1.5 text-xs font-semibold text-gray-600 dark:text-gray-300">
                  <Wrench className="h-3.5 w-3.5" /> 触发的工具 ({selected.tools.length})
                </div>
                <div className="flex flex-wrap gap-1.5">
                  {selected.tools.map((t, idx) => (
                    <span
                      key={`${t}-${idx}`}
                      className="rounded-md bg-gray-100 px-2.5 py-1 font-mono text-xs dark:bg-white/[0.08]"
                    >
                      {t}
                    </span>
                  ))}
                </div>
              </div>
            )}

            {selected.error_text && (
              <div className="mt-5 rounded-xl bg-rose-50 p-3.5 text-xs text-rose-600 dark:bg-rose-500/15 dark:text-rose-300">
                <div className="font-semibold">错误信息</div>
                <div className="mt-1 break-all font-mono">{selected.error_text}</div>
              </div>
            )}

            <button
              onClick={() => {
                const cid = selected.conversation_id;
                setSelected(null);
                onInspectSession(cid);
              }}
              className="btn-primary mt-6 h-10 w-full justify-center text-sm"
            >
              查看完整会话与上下文曲线 <ExternalLink className="h-4 w-4" />
            </button>
          </div>
        </div>
      )}
    </div>
  );
}
