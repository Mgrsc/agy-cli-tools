import { useEffect, useState } from "react";
import { Check, CloudDownload, Loader2, Pencil, RotateCcw, X } from "lucide-react";
import { ModelPrice, PricingModelEntry, PricingOverview, api, fmtTokens } from "../api";
import { pushToast } from "../lib/toast";

interface PricingViewProps {
  onPricingUpdated: () => void;
}

export function PricingView({ onPricingUpdated }: PricingViewProps) {
  const [data, setData] = useState<PricingOverview | null>(null);
  const [syncing, setSyncing] = useState(false);
  const [busyModel, setBusyModel] = useState<string | null>(null);
  const [message, setMessage] = useState<string | null>(null);
  const [editing, setEditing] = useState<string | null>(null);
  const [draft, setDraft] = useState({ input: "0", cacheRead: "0", output: "0" });

  const load = () => {
    api
      .pricing()
      .then(setData)
      .catch((e) => {
        const msg = `加载模型价格失败：${e instanceof Error ? e.message : String(e)}`;
        setMessage(msg);
        pushToast("error", msg);
      });
  };

  useEffect(() => {
    load();
  }, []);

  const handleSync = async () => {
    setSyncing(true);
    setMessage(null);
    try {
      const res = await api.syncPricing();
      const msg = `已同步 ${res.model_count} 个公开模型价格（来源：${res.source_url}）`;
      setMessage(msg);
      pushToast("ok", msg);
      load();
      onPricingUpdated();
    } catch (e) {
      const msg = `同步失败：${e instanceof Error ? e.message : String(e)}`;
      setMessage(msg);
      pushToast("error", msg);
    } finally {
      setSyncing(false);
    }
  };

  const startEdit = (m: PricingModelEntry) => {
    setEditing(m.model);
    setDraft({
      input: String(m.price?.input_per_million ?? 1.0),
      cacheRead: String(m.price?.cache_read_per_million ?? 0.1),
      output: String(m.price?.output_per_million ?? 5.0),
    });
  };

  const saveEdit = async (model: string) => {
    const input = Number(draft.input);
    const cacheRead = Number(draft.cacheRead);
    const output = Number(draft.output);
    if (
      draft.input.trim() === "" ||
      draft.cacheRead.trim() === "" ||
      draft.output.trim() === "" ||
      !Number.isFinite(input) ||
      !Number.isFinite(cacheRead) ||
      !Number.isFinite(output) ||
      input < 0 ||
      cacheRead < 0 ||
      output < 0
    ) {
      const msg = "价格必须为非负有效数字";
      setMessage(msg);
      pushToast("error", msg);
      return;
    }
    const existing = data?.observed_models.find((m) => m.model === model)?.price;
    const price: ModelPrice = {
      ...(existing ?? {}),
      input_per_million: input,
      cache_read_per_million: cacheRead,
      cache_write_per_million: existing?.cache_write_per_million ?? 0,
      output_per_million: output,
      note: "Custom override from dashboard",
    };
    setBusyModel(model);
    try {
      setMessage(null);
      await api.setCustomPrice(model, price);
      setEditing(null);
      pushToast("ok", `已保存 ${model} 自定义单价`);
      load();
      onPricingUpdated();
    } catch (e) {
      const msg = `保存失败：${e instanceof Error ? e.message : String(e)}`;
      setMessage(msg);
      pushToast("error", msg);
    } finally {
      setBusyModel(null);
    }
  };

  const resetCustom = async (model: string) => {
    setBusyModel(model);
    try {
      setMessage(null);
      await api.deleteCustomPrice(model);
      pushToast("ok", `已恢复 ${model} 默认价格`);
      load();
      onPricingUpdated();
    } catch (e) {
      const msg = `恢复默认价格失败：${e instanceof Error ? e.message : String(e)}`;
      setMessage(msg);
      pushToast("error", msg);
    } finally {
      setBusyModel(null);
    }
  };

  return (
    <div className="space-y-5">
      <div className="card flex flex-wrap items-center justify-between gap-4 px-5 py-4">
        <div>
          <div className="text-sm font-semibold text-gray-900 dark:text-gray-100">
            模型价格引擎与自定义覆盖
          </div>
          <div className="mt-1 text-xs text-gray-500 dark:text-gray-400">
            优先级：自定义覆盖 &gt; 在线同步缓存（LiteLLM / OpenRouter）&gt; 内置参考估算 · 单位 USD / 1M tokens · 缓存{" "}
            <span className="font-mono">{data?.synced_model_count ?? 0}</span> 项
            {data?.synced_at ? ` · ${data.synced_at}` : ""}
          </div>
        </div>
        <button
          disabled={syncing}
          onClick={handleSync}
          className="btn-primary h-9 px-4 text-xs"
        >
          <CloudDownload className={`h-4 w-4 ${syncing ? "animate-bounce" : ""}`} />
          {syncing ? "正在拉取在线价格..." : "同步公开模型价格"}
        </button>
      </div>

      {message && (
        <div className="rounded-xl border border-blue-500/25 bg-blue-50 px-4 py-3 text-sm text-blue-700 dark:bg-blue-500/15 dark:text-blue-300">
          {message}
        </div>
      )}

      <div className="card overflow-hidden">
        <div className="overflow-x-auto">
          <table className="w-full text-left text-sm">
            <thead>
              <tr className="border-b border-gray-200 bg-gray-50 text-xs font-medium text-gray-500 dark:border-white/[0.08] dark:bg-white/[0.03] dark:text-gray-400">
                <th className="px-4 py-3">观测到的模型</th>
                <th className="px-4 py-3">来源 / 匹配键</th>
                <th className="px-4 py-3 text-right">请求 / Token</th>
                <th className="px-4 py-3 text-right">输入 ($/1M)</th>
                <th className="px-4 py-3 text-right">缓存读 ($/1M)</th>
                <th className="px-4 py-3 text-right">输出 ($/1M)</th>
                <th className="px-4 py-3 text-right">操作</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-gray-100 font-mono text-xs tabular-nums dark:divide-white/[0.06]">
              {data?.observed_models.map((m) => {
                const isEditing = editing === m.model;
                return (
                  <tr key={m.model} className="hover:bg-gray-50/70 dark:hover:bg-white/[0.02]">
                    <td className="px-4 py-3">
                      <div className="font-semibold text-gray-900 dark:text-gray-100">{m.model}</div>
                      <div className="text-[11px] text-gray-400">{m.model_family}</div>
                    </td>
                    <td className="px-4 py-3">
                      <span
                        className={`inline-flex rounded-md px-2 py-0.5 text-[11px] font-medium ${
                          m.resolved_source === "custom"
                            ? "bg-blue-50 text-blue-700 dark:bg-blue-500/15 dark:text-blue-300"
                            : m.resolved_source.startsWith("synced")
                            ? "bg-emerald-50 text-emerald-700 dark:bg-emerald-500/15 dark:text-emerald-300"
                            : m.resolved_source === "builtin-estimate"
                            ? "bg-amber-50 text-amber-700 dark:bg-amber-500/15 dark:text-amber-300"
                            : "bg-gray-100 text-gray-600 dark:bg-white/10 dark:text-gray-400"
                        }`}
                      >
                        {m.resolved_source}
                      </span>
                      {m.matched_key && (
                        <div className="mt-1 text-[11px] text-gray-400">{m.matched_key}</div>
                      )}
                    </td>
                    <td className="px-4 py-3 text-right">
                      <div>{m.requests.toLocaleString()} 次</div>
                      <div className="text-[11px] text-gray-400">{fmtTokens(m.total_tokens)}</div>
                    </td>
                    <td className="px-4 py-3 text-right">
                      {isEditing ? (
                        <input
                          value={draft.input}
                          onChange={(e) => setDraft({ ...draft, input: e.target.value })}
                          className="h-8 w-24 rounded-lg border border-blue-500 bg-white px-2 text-right text-xs outline-none dark:bg-[#0d0f12]"
                        />
                      ) : (
                        `$${(m.price?.input_per_million ?? 0).toFixed(3)}`
                      )}
                    </td>
                    <td className="px-4 py-3 text-right">
                      {isEditing ? (
                        <input
                          value={draft.cacheRead}
                          onChange={(e) => setDraft({ ...draft, cacheRead: e.target.value })}
                          className="h-8 w-24 rounded-lg border border-blue-500 bg-white px-2 text-right text-xs outline-none dark:bg-[#0d0f12]"
                        />
                      ) : (
                        `$${(m.price?.cache_read_per_million ?? 0).toFixed(3)}`
                      )}
                    </td>
                    <td className="px-4 py-3 text-right">
                      {isEditing ? (
                        <input
                          value={draft.output}
                          onChange={(e) => setDraft({ ...draft, output: e.target.value })}
                          className="h-8 w-24 rounded-lg border border-blue-500 bg-white px-2 text-right text-xs outline-none dark:bg-[#0d0f12]"
                        />
                      ) : (
                        `$${(m.price?.output_per_million ?? 0).toFixed(3)}`
                      )}
                    </td>
                    <td className="px-4 py-3 text-right">
                      {isEditing ? (
                        <div className="inline-flex gap-1.5">
                          <button
                            disabled={busyModel === m.model}
                            onClick={() => void saveEdit(m.model)}
                            className="flex h-8 w-8 items-center justify-center rounded-lg bg-zinc-900 text-white hover:bg-zinc-800 disabled:opacity-50 dark:bg-zinc-100 dark:text-zinc-900 dark:hover:bg-white"
                            title="保存"
                          >
                            {busyModel === m.model ? (
                              <Loader2 className="h-3.5 w-3.5 animate-spin" />
                            ) : (
                              <Check className="h-4 w-4" />
                            )}
                          </button>
                          <button
                            disabled={busyModel === m.model}
                            onClick={() => setEditing(null)}
                            className="flex h-8 w-8 items-center justify-center rounded-lg bg-gray-100 text-gray-600 disabled:opacity-50 dark:bg-white/10 dark:text-gray-300"
                            title="取消"
                          >
                            <X className="h-4 w-4" />
                          </button>
                        </div>
                      ) : (
                        <div className="inline-flex gap-1.5">
                          <button
                            disabled={busyModel === m.model}
                            onClick={() => startEdit(m)}
                            className="flex h-8 w-8 items-center justify-center rounded-lg border border-gray-200 text-gray-500 transition hover:bg-gray-50 hover:text-gray-900 disabled:opacity-50 dark:border-white/10 dark:hover:bg-white/10"
                            title="自定义单价"
                          >
                            <Pencil className="h-3.5 w-3.5" />
                          </button>
                          {m.resolved_source === "custom" && (
                            <button
                              disabled={busyModel === m.model}
                              onClick={() => void resetCustom(m.model)}
                              className="flex h-8 w-8 items-center justify-center rounded-lg border border-gray-200 text-gray-500 transition hover:border-rose-500/30 hover:text-rose-500 disabled:opacity-50 dark:border-white/10"
                              title="恢复默认价格"
                            >
                              {busyModel === m.model ? (
                                <Loader2 className="h-3.5 w-3.5 animate-spin" />
                              ) : (
                                <RotateCcw className="h-3.5 w-3.5" />
                              )}
                            </button>
                          )}
                        </div>
                      )}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      </div>
    </div>
  );
}
