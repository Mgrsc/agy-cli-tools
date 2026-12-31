const DANGEROUS_FORMULA_RE = /^[\s\u0000-\u001f]*[=+\-@\t\r]/;

function escapeCell(value: string | number): string {
  let text = String(value);
  if (typeof value === "string" && DANGEROUS_FORMULA_RE.test(text)) {
    text = `'${text}`;
  }
  return /[",\n\r]/.test(text) ? `"${text.replace(/"/g, '""')}"` : text;
}

export function toCsv(header: string[], rows: Array<Array<string | number>>): string {
  return [header, ...rows].map((r) => r.map(escapeCell).join(",")).join("\r\n");
}

export function downloadText(filename: string, content: string, mime: string): void {
  const url = URL.createObjectURL(new Blob(["\ufeff", content], { type: `${mime};charset=utf-8` }));
  const a = document.createElement("a");
  a.href = url;
  a.download = filename;
  document.body.appendChild(a);
  a.click();
  a.remove();
  window.setTimeout(() => URL.revokeObjectURL(url), 1000);
}
