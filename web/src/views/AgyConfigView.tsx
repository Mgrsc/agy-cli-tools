import { useEffect, useState } from "react";
import { McpPanel } from "./agyconfig/McpPanel";
import { PluginsPanel } from "./agyconfig/PluginsPanel";
import { RawJsonPanel } from "./agyconfig/RawJsonPanel";
import { RulesPanel } from "./agyconfig/RulesPanel";
import { SettingsPanel, SettingsSectionId } from "./agyconfig/SettingsPanel";
import { SkillsPanel } from "./agyconfig/SkillsPanel";

const SUB_TABS = [
  { id: "settings", label: "参数" },
  { id: "rules", label: "提示词" },
  { id: "mcp", label: "MCP" },
  { id: "skills", label: "Skills" },
  { id: "plugins", label: "插件" },
  { id: "raw", label: "高级 JSON" },
] as const;

type SubTab = (typeof SUB_TABS)[number]["id"];

export type AgyConfigFocus = "compact";

interface AgyConfigViewProps {
  initialFocus?: AgyConfigFocus | null;
  onClearInitialFocus?: () => void;
}

export function AgyConfigView({ initialFocus, onClearInitialFocus }: AgyConfigViewProps = {}) {
  const [sub, setSub] = useState<SubTab>("settings");
  const [settingsSection, setSettingsSection] = useState<SettingsSectionId | null>(
    initialFocus === "compact" ? "env" : null
  );

  useEffect(() => {
    if (initialFocus === "compact") {
      setSub("settings");
      setSettingsSection("env");
      onClearInitialFocus?.();
    }
  }, [initialFocus, onClearInitialFocus]);

  return (
    <div className="space-y-5">
      <div role="tablist" className="flex flex-wrap gap-1 rounded-xl border border-gray-200 bg-white p-1 dark:border-white/10 dark:bg-white/[0.03]">
        {SUB_TABS.map((t) => (
          <button
            key={t.id}
            role="tab"
            aria-selected={sub === t.id}
            type="button"
            onClick={() => setSub(t.id)}
            className={`rounded-lg px-4 py-1.5 text-sm font-medium transition ${
              sub === t.id
                ? "bg-zinc-900 text-white dark:bg-zinc-100 dark:text-zinc-900"
                : "text-gray-600 hover:bg-gray-100 dark:text-gray-300 dark:hover:bg-white/[0.06]"
            }`}
          >
            {t.label}
          </button>
        ))}
      </div>
      {sub === "settings" && (
        <SettingsPanel
          initialSection={settingsSection}
          onConsumedInitialSection={() => setSettingsSection(null)}
        />
      )}
      {sub === "rules" && <RulesPanel />}
      {sub === "mcp" && <McpPanel />}
      {sub === "skills" && <SkillsPanel />}
      {sub === "plugins" && <PluginsPanel />}
      {sub === "raw" && <RawJsonPanel />}
    </div>
  );
}
