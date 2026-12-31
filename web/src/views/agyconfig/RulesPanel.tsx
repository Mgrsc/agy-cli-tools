import { useCallback, useEffect, useState } from "react";
import { Save, Plus } from "lucide-react";
import { AgyRules, api } from "../../api";
import { BackupsList, DiffView, Notice, SectionCard, estTokens, ghostBtn, primaryBtn, textareaCls, useFlash } from "./shared";

const CONTEXT_ECONOMY_SNIPPET = `
# Context Economy

- Batch independent reads, searches and edits into one parallel tool-call turn.
- Read each file once using line ranges; never re-read unchanged content.
- Never poll background tasks; wait for completion notifications.
- When context nears ~100k tokens, advise the user to /compact or start a new session and persist conclusions in \`.dev/\`.
`;

export function RulesPanel() {
  const [rules, setRules] = useState<AgyRules | null>(null);
  const [text, setText] = useState("");
  const [busy, setBusy] = useState(false);
  const [backupKey, setBackupKey] = useState(0);
  const { flash, ok, fail } = useFlash();

  const load = useCallback(() => {
    api
      .agyRules()
      .then((r) => {
        setRules(r);
        setText(r.content);
      })
      .catch(fail);
  }, [fail]);

  useEffect(load, [load]);

  const dirty = rules !== null && text !== rules.content;
  const hasSnippet = text.includes("# Context Economy");

  const save = async () => {
    setBusy(true);
    try {
      const r = await api.agyPutRules(text);
      setRules(r);
      setText(r.content);
      setBackupKey((k) => k + 1);
      ok("已保存 GEMINI.md（新会话生效）");
    } catch (e) {
      fail(e);
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="space-y-5">
      <SectionCard
        title="全局提示词（~/.gemini/GEMINI.md）"
        desc={
          <>
            每一步都会携带整份提示词，因此它的体积会随步数累积。当前约{" "}
            <span className="font-mono">{estTokens(text).toLocaleString()}</span> tokens（估算）·{" "}
            <span className="font-mono">{new Blob([text]).size.toLocaleString()}</span> 字节
            {dirty && <span className="ml-2 text-amber-600 dark:text-amber-400">有未保存修改</span>}
          </>
        }
        actions={
          <div className="flex gap-2">
            <button
              type="button"
              className={ghostBtn}
              disabled={hasSnippet}
              title={hasSnippet ? "已包含上下文经济提示词" : "追加精简的上下文经济提示词"}
              onClick={() => setText((t) => `${t.replace(/\s+$/, "")}\n${CONTEXT_ECONOMY_SNIPPET}`)}
            >
              <Plus className="h-4 w-4" />
              插入上下文经济提示词
            </button>
            <button type="button" className={primaryBtn} disabled={!dirty || busy} onClick={save}>
              <Save className="h-4 w-4" />
              保存
            </button>
          </div>
        }
      >
        <textarea
          aria-label="GEMINI.md 内容"
          spellCheck={false}
          className={`${textareaCls} h-[60vh] resize-y`}
          value={text}
          onChange={(e) => setText(e.target.value)}
        />
        <div className="mt-4 space-y-3">
          <DiffView before={rules?.content ?? ""} after={text} />
          <Notice flash={flash} />
          <BackupsList kind="rules" refreshKey={backupKey} onRestored={load} />
        </div>
      </SectionCard>
    </div>
  );
}
