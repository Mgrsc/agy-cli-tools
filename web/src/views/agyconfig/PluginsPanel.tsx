import { useEffect, useState } from "react";
import { AgyPlugin, api } from "../../api";
import { Badge, Notice, SectionCard, useFlash } from "./shared";

export function PluginsPanel() {
  const [plugins, setPlugins] = useState<AgyPlugin[]>([]);
  const { flash, fail } = useFlash();

  useEffect(() => {
    api.agyPlugins().then(setPlugins).catch(fail);
  }, [fail]);

  return (
    <SectionCard
      title="插件"
      desc="只读视图：~/.gemini/config/plugins 下的插件及其带来的 skills、规则、MCP 与 hooks。官方未提供启停开关，如需移除请手动删除插件目录。"
    >
      <Notice flash={flash} />
      <div className="overflow-x-auto rounded-lg border border-gray-200 dark:border-white/10">
        <table className="w-full text-left text-xs">
          <thead className="bg-gray-50 text-gray-500 dark:bg-white/[0.03] dark:text-gray-400">
            <tr>
              <th className="px-3 py-2">插件</th>
              <th className="px-3 py-2">版本</th>
              <th className="px-3 py-2">描述</th>
              <th className="px-3 py-2 text-right">Skills</th>
              <th className="px-3 py-2 text-right">规则</th>
              <th className="px-3 py-2">MCP / Hooks</th>
            </tr>
          </thead>
          <tbody className="divide-y divide-gray-100 dark:divide-white/[0.06]">
            {plugins.map((p) => (
              <tr key={p.name}>
                <td className="px-3 py-2 font-mono font-medium text-gray-900 dark:text-gray-100">{p.name}</td>
                <td className="px-3 py-2 font-mono">{p.version ?? "-"}</td>
                <td className="max-w-md truncate px-3 py-2 text-gray-500 dark:text-gray-400" title={p.description ?? ""}>
                  {p.description ?? "-"}
                </td>
                <td className="px-3 py-2 text-right font-mono tabular-nums">{p.skills}</td>
                <td className="px-3 py-2 text-right font-mono tabular-nums">{p.rules}</td>
                <td className="space-x-1 px-3 py-2">
                  {p.has_mcp && <Badge tone="blue">MCP</Badge>}
                  {p.has_hooks && <Badge tone="amber">Hooks</Badge>}
                  {!p.has_mcp && !p.has_hooks && <span className="text-gray-400">-</span>}
                </td>
              </tr>
            ))}
            {plugins.length === 0 && (
              <tr>
                <td colSpan={6} className="px-3 py-4 text-center text-gray-400">
                  未发现插件
                </td>
              </tr>
            )}
          </tbody>
        </table>
      </div>
    </SectionCard>
  );
}
