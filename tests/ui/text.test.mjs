// 文案与判定规则：npm run test:ui
import assert from "node:assert/strict";
import test from "node:test";
import { backgroundFrom, railFrom, hueFrom, resolveTheme, themeModeFrom } from "../../src/lib/appearance.ts";
import { compareWords, dependencyText, launchWords, mcpAccess, mcpPlaces, mcpSlots, permissionLines, requestLead, since } from "../../src/lib/text.ts";

const agent = (type, adapterConfig = null) => ({ id: type, name: type, type, skillsPath: "", userTags: [], adapterConfig });

test("mcpAccess 就是后端的四种状态；自定义工具只看有没有填全", () => {
  for (const state of ["writable", "readonly", "unverified", "unsupported"]) {
    assert.equal(mcpAccess(agent("cursor"), { mcp: { state, reason: null, entries: [] } }), state);
  }
  assert.equal(mcpAccess(agent("codex"), undefined), "unsupported", "没有预设信息时不能当作可写");
  assert.equal(mcpAccess(agent("custom", { mcpFormat: "generic", mcpConfigPath: "D:/a.json" })), "writable");
  assert.equal(mcpAccess(agent("custom", { mcpFormat: "", mcpConfigPath: "" })), "unsupported");
  assert.equal(mcpAccess(agent("custom", { mcpFormat: "generic", mcpConfigPath: "" })), "unsupported");
});

test("mcpPlaces：内置工具按预设逐份列出，Qoder 两份各带名字，自定义工具一份", () => {
  const qoder = agent("qoder");
  qoder.name = "Qoder";
  const preset = {
    mcp: {
      state: "writable", reason: null,
      entries: [
        { target: "qoder.ide", label: "IDE", configPath: "C:/x/.qoder/mcp.json", defaultPath: "C:/x/.qoder/mcp.json", writable: true, reason: null },
        { target: "qoder.cli", label: "CLI", configPath: null, defaultPath: "C:/x/.qoder/settings.json", writable: false, reason: "配置是 YAML，还不能保住注释，暂时只能导入" },
      ],
    },
  };
  assert.deepEqual(mcpPlaces(qoder, preset), [
    { target: "qoder.ide", name: "Qoder IDE", path: "C:/x/.qoder/mcp.json", writable: true, reason: null },
    { target: "qoder.cli", name: "Qoder CLI", path: null, writable: false, reason: "配置是 YAML，还不能保住注释，暂时只能导入" },
  ]);
  // 只有一份时不带后缀；这个平台没有位置时 path 为 null。
  const codex = agent("codex");
  codex.name = "Codex";
  assert.deepEqual(
    mcpPlaces(codex, { mcp: { state: "writable", reason: null, entries: [{ target: "codex", label: "", configPath: "C:/x/config.toml", defaultPath: "C:/x/config.toml", writable: true, reason: null }] } }),
    [{ target: "codex", name: "Codex", path: "C:/x/config.toml", writable: true, reason: null }],
  );
  // 自定义工具：格式和路径都填了才有一份可写位置。
  const custom = agent("custom", { mcpFormat: "generic", mcpConfigPath: "D:/a.json" });
  custom.name = "团队终端";
  assert.deepEqual(mcpPlaces(custom, undefined), [{ target: "custom:custom", name: "团队终端", path: "D:/a.json", writable: true, reason: null }]);
  assert.deepEqual(mcpPlaces(agent("custom", { mcpFormat: "", mcpConfigPath: "" }), undefined), []);
  assert.deepEqual(mcpPlaces(agent("claude"), { mcp: { state: "unverified", reason: "待实测", entries: [] } }), []);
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

test("玻璃背景与左栏偏好只接受已知选项，缺省或过期时用纯色和展开", () => {
  for (const value of [null, "", "custom"]) {
    assert.equal(backgroundFrom(value), "solid");
    assert.equal(railFrom(value), "expanded");
  }
  for (const value of ["solid", "gradient", "wallpaper"]) assert.equal(backgroundFrom(value), value);
  for (const value of ["expanded", "compact"]) assert.equal(railFrom(value), value);
});
