import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";
import ts from "typescript";

const source = readFileSync(new URL("../src/updateNotes.ts", import.meta.url), "utf8");
const compiled = ts.transpileModule(source, {
  compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.CommonJS },
}).outputText;
const mod = { exports: {} };
vm.runInContext(compiled, vm.createContext({ module: mod, exports: mod.exports }));
const { parseUpdateNotes } = mod.exports;
const plain = (value) => JSON.parse(JSON.stringify(value));

const releaseBody = `# Pane v0.13.9 — 更新弹窗 / 下载 / 修复

| 系统 \\ 架构 | x86_64 | arm64 |
| --- | --- | --- |
| Windows | [exe](https://example.invalid/a.exe) (21.0 MB) | — |

## 新增
- **单卡片更新弹窗**：显示本次更新和更多改动。
- **跳过此版本**：下次不再提醒同一个版本。

## 变更
- 下载时在弹窗里显示进度，
  后台下载仍会显示在页首进度条。

## 修复
- 修复更新失败后按钮不恢复的问题。
- ……

\`\`\`
- not a note
\`\`\`
`;

test("release notes split into featured bullets and the scrollable remainder", () => {
  const notes = parseUpdateNotes(releaseBody);
  assert.deepEqual(plain(notes.featured), [
    "**单卡片更新弹窗**：显示本次更新和更多改动。",
    "**跳过此版本**：下次不再提醒同一个版本。",
    "下载时在弹窗里显示进度， 后台下载仍会显示在页首进度条。",
  ]);
  assert.deepEqual(plain(notes.more), [
    "修复更新失败后按钮不恢复的问题。",
    "……",
  ]);
});

test("empty and null release notes degrade to no items", () => {
  assert.deepEqual(plain(parseUpdateNotes(null)), { featured: [], more: [] });
  assert.deepEqual(plain(parseUpdateNotes("   \n\n")), { featured: [], more: [] });
  assert.deepEqual(plain(parseUpdateNotes("# Title\n\n| a | b |\n| - | - |\n")), { featured: [], more: [] });
});

test("paragraph-only bodies still surface text and CRLF is normalized", () => {
  const notes = parseUpdateNotes("# Note\r\n\r\nFirst line\r\nsecond line.\r\n");
  assert.deepEqual(plain(notes), { featured: ["First line second line."], more: [] });
});

test("fewer bullets than the featured limit leave more empty", () => {
  assert.deepEqual(plain(parseUpdateNotes("- one\n- two")), { featured: ["one", "two"], more: [] });
});
