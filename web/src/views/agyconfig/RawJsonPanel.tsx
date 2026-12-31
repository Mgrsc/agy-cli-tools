import { useCallback, useEffect, useState } from "react";
import { Save, Wand2 } from "lucide-react";
import { api } from "../../api";
import { BackupsList, DiffView, Notice, SectionCard, ghostBtn, primaryBtn, textareaCls, useFlash } from "./shared";

function validate(text: string): string | null {
  try {
    const value: unknown = JSON.parse(text);
    if (typeof value !== "object" || value === null || Array.isArray(value)) {
      return "顶层必须是 JSON 对象";
    }
    return null;
  } catch (e) {
    return e instanceof Error ? e.message : String(e);
  }
}

export function RawJsonPanel() {
  const [saved, setSaved] = useState("");
  const [text, setText] = useState("");
  const [busy, setBusy] = useState(false);
  const [backupKey, setBackupKey] = useState(0);
  const { flash, ok, fail } = useFlash();

  const load = useCallback(() => {
    api
      .agySettingsRaw()
      .then((r) => {
        setSaved(r.content);
        setText(r.content);
      })
      .catch(fail);
  }, [fail]);

  useEffect(load, [load]);

  const error = validate(text);
  const dirty = text !== saved;

  const format = () => {
    try {
      setText(`${JSON.stringify(JSON.parse(text), null, 2)}\n`);
    } catch (e) {
      fail(e);
    }
  };

  const save = async () => {
    setBusy(true);
    try {
      const r = await api.agyPutSettingsRaw(text);
      setSaved(r.content);
      setText(r.content);
      setBackupKey((k) => k + 1);
      ok("已保存 settings.json（新会话生效，旧版本已备份）");
    } catch (e) {
      fail(e);
    } finally {
      setBusy(false);
    }
  };

  return (
    <SectionCard
      title="高级 JSON（settings.json 原文）"
      desc="直接编辑完整的 ~/.gemini/antigravity-cli/settings.json，包括受信任工作区和实验性键。agy 不认识的键可能被忽略，写错类型可能导致 agy 启动异常，出问题可在下方历史备份中恢复。"
      actions={
        <div className="flex gap-2">
          <button type="button" className={ghostBtn} onClick={format} disabled={error !== null}>
            <Wand2 className="h-4 w-4" />
            格式化
          </button>
          <button type="button" className={ghostBtn} onClick={() => setText(saved)} disabled={!dirty}>
            放弃修改
          </button>
          <button type="button" className={primaryBtn} onClick={save} disabled={!dirty || busy || error !== null}>
            <Save className="h-4 w-4" />
            保存
          </button>
        </div>
      }
    >
      <textarea
        aria-label="settings.json 内容"
        spellCheck={false}
        className={`${textareaCls} h-[60vh] resize-y`}
        value={text}
        onChange={(e) => setText(e.target.value)}
      />
      <div
        className={`mt-2 text-xs ${error ? "text-red-600 dark:text-red-400" : "text-emerald-600 dark:text-emerald-400"}`}
      >
        {error ? `JSON 无效：${error}` : "JSON 有效"}
        {dirty && !error && <span className="ml-2 text-amber-600 dark:text-amber-400">有未保存修改</span>}
      </div>
      <div className="mt-4 space-y-3">
        <DiffView before={saved} after={text} />
        <Notice flash={flash} />
        <BackupsList kind="settings" refreshKey={backupKey} onRestored={load} />
      </div>
    </SectionCard>
  );
}
