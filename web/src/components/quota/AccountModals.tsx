import { Check, Copy, ExternalLink, RefreshCw, X } from "lucide-react";

interface ImportAccountModalProps {
  importing: boolean;
  onClose: () => void;
  onConfirm: () => void;
}

export function ImportAccountModal({
  importing,
  onClose,
  onConfirm,
}: ImportAccountModalProps) {
  return (
    <div
      role="dialog"
      aria-modal="true"
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4 backdrop-blur-xs"
      onClick={onClose}
      onKeyDown={(e) => {
        if (e.key === "Escape") onClose();
      }}
    >
      <div className="card w-full max-w-md p-5 shadow-xl" onClick={(e) => e.stopPropagation()}>
        <div className="flex items-center justify-between border-b border-zinc-200 pb-3 dark:border-white/[0.08]">
          <h3 className="text-sm font-semibold">导入本机当前 agy 登录账号</h3>
          <button
            onClick={onClose}
            className="rounded-md p-1 text-zinc-400 hover:bg-zinc-100 hover:text-zinc-700 dark:hover:bg-white/10 dark:hover:text-zinc-200"
          >
            <X className="h-4 w-4" />
          </button>
        </div>
        <div className="mt-4 space-y-4">
          <p className="text-sm text-zinc-600 dark:text-zinc-400">
            读取本机 <code className="font-mono text-xs">antigravity-oauth-token-unified</code>{" "}
            凭据文件入库，无需重新登录。账号将以绑定邮箱作为唯一标识。
          </p>
          <div className="flex justify-end gap-2 pt-1">
            <button
              onClick={onClose}
              className="btn-ghost h-8 px-3.5 text-xs"
            >
              取消
            </button>
            <button
              onClick={onConfirm}
              disabled={importing}
              className="btn-primary h-8 px-3.5 text-xs"
            >
              {importing ? "导入中..." : "确认导入"}
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}

interface OAuthAccountModalProps {
  oauthUrl: string | null;
  oauthCallbackInput: string;
  startingOauth: boolean;
  submittingOauthCallback: boolean;
  copiedOauth: boolean;
  onChangeCallback: (value: string) => void;
  onCopyUrl: () => void;
  onRestart: () => void;
  onSubmit: () => void;
  onClose: () => void;
}

export function OAuthAccountModal({
  oauthUrl,
  oauthCallbackInput,
  startingOauth,
  submittingOauthCallback,
  copiedOauth,
  onChangeCallback,
  onCopyUrl,
  onRestart,
  onSubmit,
  onClose,
}: OAuthAccountModalProps) {
  return (
    <div
      role="dialog"
      aria-modal="true"
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4 backdrop-blur-xs"
      onClick={onClose}
      onKeyDown={(e) => {
        if (e.key === "Escape") onClose();
      }}
    >
      <div className="card w-full max-w-lg p-5 shadow-xl" onClick={(e) => e.stopPropagation()}>
        <div className="flex items-center justify-between border-b border-zinc-200 pb-3 dark:border-white/[0.08]">
          <h3 className="text-sm font-semibold">通过 Google OAuth 添加账号</h3>
          <button
            onClick={onClose}
            className="rounded-md p-1 text-zinc-400 hover:bg-zinc-100 hover:text-zinc-700 dark:hover:bg-white/10 dark:hover:text-zinc-200"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        <div className="mt-4 space-y-4 text-sm">
          <div className="card-muted space-y-2.5 p-3.5">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <span className="text-xs font-medium text-zinc-700 dark:text-zinc-200">
                第 1 步：打开 Google 授权页
              </span>
              <div className="flex items-center gap-1.5">
                {oauthUrl && (
                  <>
                    <a
                      href={oauthUrl}
                      target="_blank"
                      rel="noreferrer"
                      className="btn-primary h-7 px-2.5 text-xs"
                    >
                      <ExternalLink className="h-3.5 w-3.5" />
                      打开授权页
                    </a>
                    <button onClick={onCopyUrl} className="btn-ghost h-7 px-2.5 text-xs">
                      {copiedOauth ? (
                        <Check className="h-3.5 w-3.5 text-emerald-500" />
                      ) : (
                        <Copy className="h-3.5 w-3.5" />
                      )}
                      {copiedOauth ? "已复制" : "复制"}
                    </button>
                  </>
                )}
                <button
                  onClick={onRestart}
                  disabled={startingOauth}
                  className="btn-ghost h-7 px-2.5 text-xs"
                >
                  <RefreshCw className={`h-3.5 w-3.5 ${startingOauth ? "animate-spin" : ""}`} />
                  重建
                </button>
              </div>
            </div>
            <div className="truncate font-mono text-xs text-zinc-500 dark:text-zinc-400">
              {startingOauth ? "正在生成授权链接..." : oauthUrl || "点击重建生成授权链接"}
            </div>
          </div>

          <div className="space-y-2.5">
            <div className="text-xs font-medium text-zinc-700 dark:text-zinc-200">
              第 2 步：若跨设备访问导致 <code className="font-mono">127.0.0.1</code>{" "}
              无法跳转，把地址栏 URL 粘贴回来即可
            </div>
            <input
              type="text"
              placeholder="http://127.0.0.1:.../oauth-callback?state=...&code=..."
              value={oauthCallbackInput}
              onChange={(e) => onChangeCallback(e.target.value)}
              onKeyDown={(e) => e.key === "Enter" && onSubmit()}
              className="h-9 w-full rounded-md border border-zinc-200 bg-white px-3 font-mono text-xs outline-none focus:border-zinc-500 dark:border-white/10 dark:bg-[#0c0d10] dark:focus:border-zinc-400"
            />
            <div className="flex justify-end gap-2 pt-1">
              <button onClick={onClose} className="btn-ghost h-8 px-3.5 text-xs">
                关闭
              </button>
              <button
                onClick={onSubmit}
                disabled={submittingOauthCallback || !oauthCallbackInput.trim()}
                className="btn-primary h-8 px-3.5 text-xs"
              >
                {submittingOauthCallback ? "提交中..." : "完成导入"}
              </button>
            </div>
          </div>
        </div>
      </div>
    </div>
  );
}
