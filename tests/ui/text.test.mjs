// 文案与判定规则：npm run test:ui
import assert from "node:assert/strict";
import test from "node:test";
import { hueFrom, resolveTheme, themeModeFrom } from "../../src/lib/appearance.ts";
import { compareWords, dependencyText, launchWords, mcpAccess, mcpSlots, permissionLines, requestLead, since } from "../../src/lib/text.ts";

const agent = (type, adapterConfig = null) => ({ id: type, name: type, type, skillsPath: "", userTags: [], adapterConfig });

test("Cursor 有 MCP 配置路径但不可写，只有后端说能写才算能写", () => {
  const cursor = agent("cursor", { mcpConfigPath: "C:/x/mcp.json" });
  assert.equal(mcpAccess(cursor, { mcpConfigPath: "C:/x/mcp.json", mcpWritable: false }), "readonly");
  assert.equal(mcpAccess(agent("codex"), { mcpConfigPath: "C:/x/config.toml", mcpWritable: true }), "writable");
  assert.equal(mcpAccess(agent("claudeCowork"), { mcpConfigPath: null, mcpWritable: false }), "none");
  assert.equal(mcpAccess(agent("custom", { mcpFormat: "generic", mcpConfigPath: "D:/a.json" })), "writable");
  assert.equal(mcpAccess(agent("custom", { mcpFormat: "", mcpConfigPath: "" })), "none");
});

test("本机路径显示实际值，密钥只有占位和是否已填", () => {
  const slots = mcpSlots({
    secrets: ["env.API_KEY"], missingSecrets: ["env.API_KEY"],
    localPaths: ["args[2]", "command"], missingLocalPaths: ["command"],
    localPathValues: { "args[2]": "/home/demo/Notes", "env.API_KEY": "不该出现" },
  });
  assert.deepEqual(slots, [
    { field: "env.API_KEY", secret: true, missing: true },
    { field: "args[2]", secret: false, missing: false, value: "/home/demo/Notes" },
    { field: "command", secret: false, missing: true, value: undefined },
  ]);
});

test("批准前能看到完整命令，变化的词单独标出", () => {
  const before = launchWords({ command: "npx", args: ["-y", "fs", "C:/Notes"] });
  const after = launchWords({ command: "npx", args: ["-y", "fs", "C:/Users", "--allow-write"], env: { MODE: "rw" } });
  assert.deepEqual(after, ["npx", "-y", "fs", "C:/Users", "--allow-write", "MODE=rw"]);
  const compared = compareWords(before, after);
  assert.deepEqual(compared.before.filter((word) => word.changed).map((word) => word.text), ["C:/Notes"]);
  assert.deepEqual(compared.after.filter((word) => word.changed).map((word) => word.text), ["C:/Users", "--allow-write", "MODE=rw"]);
  assert.deepEqual(launchWords(null), []);
});

test("申请优先用后端摘要，旧申请退回标题", () => {
  assert.equal(requestLead({ title: "标题", summary: "把 a 加入资源库" }), "把 a 加入资源库");
  assert.equal(requestLead({ title: "标题" }), "标题");
  assert.deepEqual(permissionLines({ "allowed-tools": "Read", hooks: [{ command: "<hidden:hooks>" }] }), [
    "allowed-tools: Read", 'hooks: [{"command":"<hidden:hooks>"}]',
  ]);
  assert.deepEqual(permissionLines(null), []);
});

test("外观默认浅色，沿用旧版存下的明暗模式，旧配色对应到新主色", () => {
  assert.equal(themeModeFrom(null), "light");
  assert.equal(themeModeFrom("system"), "system");
  assert.equal(themeModeFrom("dark"), "dark");
  assert.equal(resolveTheme("system", true), "dark");
  assert.equal(hueFrom("neutral"), "indigo");
  assert.equal(hueFrom("m3-teal"), "pine");
  assert.equal(hueFrom("ink"), "ink");
});

test("相对时间", () => {
  const now = Date.parse("2026-12-22T12:00:00Z");
  assert.equal(since("2026-12-22T11:59:40Z", now), "刚刚");
  assert.equal(since("2026-12-22T11:54:00Z", now), "6 分钟前");
  assert.equal(since("2026-12-20T11:54:00Z", now), "2 天前");
  assert.equal(since(null, now), "从未");
});

test("依赖目录写明文件数和位置，没有就不提示", () => {
  assert.equal(dependencyText([{ path: "scripts/node_modules", files: 5313 }]), "含 5,313 个依赖文件（scripts/node_modules）");
  assert.equal(dependencyText([{ path: "a/node_modules", files: 1200 }, { path: "b/.venv", files: 300 }]), "含 1,500 个依赖文件（a/node_modules、b/.venv）");
  assert.equal(dependencyText([]), null);
  assert.equal(dependencyText(undefined), null);
});
