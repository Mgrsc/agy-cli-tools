export type DiffKind = "eq" | "add" | "del" | "skip";

export interface DiffLine {
  kind: DiffKind;
  text: string;
  oldNo?: number;
  newNo?: number;
}

const MAX_DIFF_CELLS = 4_000_000;
const CONTEXT_LINES = 3;

function splitLines(text: string): string[] {
  if (text === "") return [];
  const lines = text.split("\n");
  if (lines[lines.length - 1] === "") lines.pop();
  return lines;
}

function lcsOps(a: string[], b: string[]): DiffLine[] {
  const n = a.length;
  const m = b.length;
  if ((n + 1) * (m + 1) > MAX_DIFF_CELLS) {
    return [
      ...a.map((text, i): DiffLine => ({ kind: "del", text, oldNo: i + 1 })),
      ...b.map((text, i): DiffLine => ({ kind: "add", text, newNo: i + 1 })),
    ];
  }
  const width = m + 1;
  const table = new Uint32Array((n + 1) * width);
  for (let i = n - 1; i >= 0; i--) {
    for (let j = m - 1; j >= 0; j--) {
      table[i * width + j] =
        a[i] === b[j]
          ? table[(i + 1) * width + j + 1] + 1
          : Math.max(table[(i + 1) * width + j], table[i * width + j + 1]);
    }
  }
  const ops: DiffLine[] = [];
  let i = 0;
  let j = 0;
  while (i < n && j < m) {
    if (a[i] === b[j]) {
      ops.push({ kind: "eq", text: a[i], oldNo: i + 1, newNo: j + 1 });
      i++;
      j++;
    } else if (table[(i + 1) * width + j] >= table[i * width + j + 1]) {
      ops.push({ kind: "del", text: a[i], oldNo: i + 1 });
      i++;
    } else {
      ops.push({ kind: "add", text: b[j], newNo: j + 1 });
      j++;
    }
  }
  for (; i < n; i++) ops.push({ kind: "del", text: a[i], oldNo: i + 1 });
  for (; j < m; j++) ops.push({ kind: "add", text: b[j], newNo: j + 1 });
  return ops;
}

export interface DiffResult {
  lines: DiffLine[];
  added: number;
  removed: number;
}

export function diffLines(before: string, after: string): DiffResult {
  const ops = lcsOps(splitLines(before), splitLines(after));
  const added = ops.filter((o) => o.kind === "add").length;
  const removed = ops.filter((o) => o.kind === "del").length;
  const keep = new Array<boolean>(ops.length).fill(false);
  ops.forEach((op, idx) => {
    if (op.kind === "eq") return;
    for (let k = Math.max(0, idx - CONTEXT_LINES); k <= Math.min(ops.length - 1, idx + CONTEXT_LINES); k++) {
      keep[k] = true;
    }
  });
  const lines: DiffLine[] = [];
  let hidden = 0;
  ops.forEach((op, idx) => {
    if (keep[idx]) {
      if (hidden > 0) {
        lines.push({ kind: "skip", text: `… ${hidden} 行未变` });
        hidden = 0;
      }
      lines.push(op);
    } else {
      hidden++;
    }
  });
  if (hidden > 0 && added + removed > 0) lines.push({ kind: "skip", text: `… ${hidden} 行未变` });
  return { lines, added, removed };
}
