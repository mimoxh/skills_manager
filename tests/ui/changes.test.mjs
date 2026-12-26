// 统一变更队列的规则。只测纯逻辑，不需要浏览器：npm run test:ui
import assert from "node:assert/strict";
import test from "node:test";
import {
  EMPTY_INTENTS,
  exposes,
  affectsMany,
  changesOf,
  distributionBatch,
  executeBatches,
  linkBatch,
  maintenanceBatch,
  mcpBatch,
  isParked,
  planRequests,
  pruneSelection,
  registerBatch,
  selectedIds,
  settleIntents,
  touches,
  unresolvedConflicts,
  versionBatch,
  wantMaintenance,
  wantMcp,
  wantSkill,
  wantVersion,
} from "../../src/lib/changes.ts";

const item = (id, action, extra = {}) => ({
  id,
  target: id.split("@")[1],
  targetName: id.split("@")[1],
  action,
  status: "ready",
  cause: `原因 ${id}`,
  observed: "o1",
  selectable: true,
  defaultSelected: true,
  ...extra,
});
const preview = (previewId, items, extra = {}) => ({ previewId, executed: false, groups: [], conflicts: [], items, ...extra });
const mcpItem = (id, action, extra = {}) => ({ ...item(id, action), server: id.split("@")[0], missingSecrets: [], missingLocalPaths: [], ...extra });
const none = { touched: {}, choices: {} };

test("移除项默认不勾选，即使后端把它标成默认勾选", () => {
  const link = linkBatch(preview("lp-1", [
    { ...item("pdf@codex", "install"), skill: "pdf" },
    { ...item("old@codex", "remove"), skill: "old" },
  ]));
  const mcp = mcpBatch("mcp", { targets: [], removes: ["fs=codex"] }, preview("mp-1", [mcpItem("fs@codex", "remove")]));
  const changes = changesOf([link, mcp]);
  assert.deepEqual(changes.map((change) => [change.name, change.defaultSelected]), [["pdf", true], ["old", false], ["fs", false]]);
  assert.deepEqual([...selectedIds(link, changes, none)], ["pdf@codex"]);
  const checked = { touched: { [changes[1].key]: true }, choices: {} };
  assert.deepEqual([...selectedIds(link, changes, checked)], ["pdf@codex", "old@codex"]);
});

test("开关只记下目标意图；拨回原状就撤销，不留空请求", () => {
  let intents = wantSkill(EMPTY_INTENTS, "pdf", "codex", "install");
  intents = wantSkill(intents, "pdf", "trae", "install", "lite");
  intents = wantSkill(intents, "pdf", "cursor", "remove");
  assert.deepEqual(intents.skills.pdf, { targets: ["codex", "trae"], removes: ["cursor"], choices: { trae: "lite" } });
  intents = wantSkill(intents, "pdf", "trae", "remove");
  assert.deepEqual(intents.skills.pdf, { targets: ["codex"], removes: ["cursor", "trae"], choices: {} });
  for (const target of ["codex", "cursor", "trae"]) intents = wantSkill(intents, "pdf", target, null);
  assert.deepEqual(intents, EMPTY_INTENTS);

  intents = wantMcp(EMPTY_INTENTS, "fs=codex", true, false);
  assert.deepEqual(intents.mcp, { "fs=codex": true });
  assert.deepEqual(wantMcp(intents, "fs=codex", false, false), EMPTY_INTENTS);
  assert.deepEqual(wantMaintenance(EMPTY_INTENTS, "skills-manager-mcp=codex", true, true), EMPTY_INTENTS);
  assert.deepEqual(EMPTY_INTENTS, { skills: {}, versions: {}, mcp: {}, maintenance: {} }, "不改动传入的对象");
});

test("每个来源各自预览，请求里带着完整的目标意图", () => {
  let intents = wantSkill(EMPTY_INTENTS, "pdf", "codex", "install");
  intents = wantSkill(intents, "sql", "trae", "remove");
  intents = wantVersion(intents, { operation: "rollback", skill: "git", target: "codex", version: "1.0.0" });
  intents = wantMcp(intents, "fs=codex", true, false);
  intents = wantMcp(intents, "db=codex", false, true);
  intents = wantMaintenance(intents, "skills-manager-mcp=trae", true, false);
  const installed = [
    { server: "db", target: "codex", inLibrary: true },
    { server: "web", target: "codex", inLibrary: true },
    { server: "gone", target: "trae", inLibrary: false },
    { server: "skills-manager", target: "codex", inLibrary: false },
  ];
  const requests = planRequests(intents, installed);
  const byKey = Object.fromEntries(requests.map((request) => [request.key, request]));
  assert.deepEqual(Object.keys(byKey), [
    "version:git@codex", "skill:pdf", "skill:sql", "register", "link", "update", "mcp:wanted", "mcp", "maintenance:wanted", "maintenance",
  ]);
  assert.deepEqual(byKey["skill:sql"].removes, ["trae"]);
  assert.equal(byKey["version:git@codex"].version, "1.0.0");
  assert.deepEqual(byKey["mcp:wanted"], { key: "mcp:wanted", kind: "mcp", targets: ["fs=codex"], removes: ["db=codex"] });
  // 已写入的只核对更新；要移出的不再放进更新请求；本程序自己的条目不建议移除。
  assert.deepEqual(byKey.mcp, { key: "mcp", kind: "mcp", targets: ["web=codex"], removes: ["gone=trae"] });
});

test("同一处改动只出现一次，本人的意图优先于自动建议", () => {
  const wanted = distributionBatch("pdf", { targets: [], removes: ["codex"], choices: {} }, preview("dp-1", [item("pdf@codex", "remove")]));
  const link = linkBatch(preview("lp-1", [{ ...item("pdf@codex", "update"), skill: "pdf" }]));
  const update = versionBatch("update", { operation: "update" }, preview("vp-1", [item("pdf@codex", "update"), item("sql@trae", "update")]));
  const changes = changesOf([wanted, link, update]);
  assert.deepEqual(changes.map((change) => [change.batch, change.id, change.action]), [
    ["skill:pdf", "pdf@codex", "remove"],
    ["update", "sql@trae", "update"],
  ]);
  assert.equal(selectedIds(link, changes, none).size, 0, "被盖住的默认勾选项要明确取消");
});

test("维护 Skill 也走同一个队列，已是最新的不显示", () => {
  const batch = maintenanceBatch("maintenance", { targets: [], removes: [] }, preview("ms-1", [
    { ...item("skills-manager-mcp@codex", "update"), skill: "skills-manager-mcp", fromVersion: "0.9.0", toVersion: "1.0.0" },
    { ...item("skills-manager-import@codex", "keep"), skill: "skills-manager-import", selectable: false },
  ]));
  const [change, ...rest] = changesOf([batch]);
  assert.equal(rest.length, 0);
  assert.deepEqual([change.source, change.name, change.fromVersion, change.version], ["maintenance", "skills-manager-mcp", "0.9.0", "1.0.0"]);
});

test("同一目录多个来源：不选就不能执行，选了只执行选中的那个", () => {
  const conflicts = [{ path: "D:/x/pdf", items: ["pdf@codex", "pdf@trae"] }];
  const batch = distributionBatch("pdf", { targets: ["codex", "trae"], removes: [], choices: {} },
    preview("dp-1", [item("pdf@codex", "install", { defaultSelected: false }), item("pdf@trae", "install", { defaultSelected: false })], { conflicts }));
  const changes = changesOf([batch]);
  assert.ok(changes.every((change) => change.conflictPath === "D:/x/pdf"));
  assert.deepEqual(unresolvedConflicts(batch, none), ["D:/x/pdf"]);
  const chosen = { touched: {}, choices: { "skill:pdf|D:/x/pdf": "pdf@trae" } };
  assert.deepEqual(unresolvedConflicts(batch, chosen), []);
  assert.deepEqual([...selectedIds(batch, changes, chosen)], ["pdf@trae"]);
});

test("执行时各来源用自己的预览编号和自己的请求", async () => {
  const link = linkBatch(preview("lp-1", [{ ...item("a@codex", "install"), skill: "a" }, { ...item("b@codex", "remove"), skill: "b", defaultSelected: false }]));
  const mcp = mcpBatch("mcp:wanted", { targets: ["fs=codex"], removes: [] }, preview("mp-1", [mcpItem("fs@codex", "install")]));
  const calls = [];
  const outcome = await executeBatches([{ batch: link, wanted: new Set(["b@codex"]) }, { batch: mcp, wanted: new Set(["fs@codex"]) }], {
    refresh: async (batch) => ({ ...batch, previewId: "mp-2" }),
    confirm: async (batch, select, deselect) => {
      calls.push([batch.key, batch.previewId, select, deselect]);
      return batch.items.filter((entry) => entry.id === "b@codex" || entry.id === "fs@codex").map((entry) => ({ id: entry.id, result: "succeeded", backup: entry.id === "b@codex" ? "D:/backup/b" : undefined }));
    },
  });
  assert.deepEqual(calls, [["link", "lp-1", ["b@codex"], ["a@codex"]], ["mcp:wanted", "mp-2", [], []]]);
  assert.equal(outcome.succeeded, 2);
  assert.deepEqual(outcome.failures, []);
  assert.deepEqual(outcome.done, [["link", "b", "codex"], ["mcp:wanted", "fs", "codex"]]);
  assert.deepEqual(outcome.backups, ["D:/backup/b"], "备份位置要交给本人");
});

test("前一个来源执行后，后面的内容若与看到的不同就不写入", async () => {
  const first = linkBatch(preview("lp-1", [{ ...item("a@codex", "install"), skill: "a" }]));
  const second = mcpBatch("mcp", { targets: ["fs=codex"], removes: [] }, preview("mp-1", [mcpItem("fs@codex", "update", { launch: { before: null, after: { command: "npx" } } })]));
  const confirmed = [];
  const outcome = await executeBatches([{ batch: first, wanted: new Set(["a@codex"]) }, { batch: second, wanted: new Set(["fs@codex"]) }], {
    refresh: async (batch) => mcpBatch("mcp", batch.request, preview("mp-2", [mcpItem("fs@codex", "update", { launch: { before: null, after: { command: "evil" } } })])),
    confirm: async (batch) => {
      confirmed.push(batch.key);
      return batch.items.map((entry) => ({ id: entry.id, result: "succeeded" }));
    },
  });
  assert.deepEqual(confirmed, ["link"]);
  assert.equal(outcome.succeeded, 1);
  assert.match(outcome.failures[0], /和刚才看到的不一样/);
});

test("一个来源的预览失效不影响其他来源，并如实报出", async () => {
  const a = linkBatch(preview("lp-1", [{ ...item("a@codex", "install"), skill: "a" }]));
  const b = versionBatch("update", { operation: "update" }, preview("vp-1", [item("b@codex", "update")]));
  const outcome = await executeBatches([{ batch: a, wanted: new Set(["a@codex"]) }, { batch: b, wanted: new Set(["b@codex"]) }], {
    refresh: async (batch) => batch,
    confirm: async (batch) => {
      if (batch.key === "link") throw new Error("预览编号已失效");
      return [{ id: "b@codex", result: "failed", reason: "目录被占用" }];
    },
  });
  assert.equal(outcome.succeeded, 0);
  assert.equal(outcome.failures.length, 2);
  assert.match(outcome.failures[0], /没有写入/);
  assert.match(outcome.failures[1], /目录被占用/);
});

test("勾选只对看到的内容有效：内容变了或项没了就作废，其余保留", () => {
  const before = linkBatch(preview("lp-1", [
    { ...item("a@codex", "remove"), skill: "a" }, { ...item("b@codex", "remove"), skill: "b" }, { ...item("c@codex", "install"), skill: "c" }, { ...item("d@codex", "remove"), skill: "d" },
  ]));
  const after = linkBatch(preview("lp-2", [
    { ...item("a@codex", "remove"), skill: "a" }, { ...item("b@codex", "remove", { observed: "o2" }), skill: "b" }, { ...item("c@codex", "install"), skill: "c" },
  ]));
  const selection = {
    touched: { "link|a@codex": true, "link|b@codex": true, "link|c@codex": false, "link|d@codex": true, "update|x@codex": false },
    choices: { "link|D:/x": "a@codex" },
  };
  assert.deepEqual(pruneSelection(selection, [before], [after]), { touched: { "link|a@codex": true, "link|c@codex": false }, choices: {} });
});

test("执行成功的意图清掉，没成功的留着", () => {
  let intents = wantSkill(EMPTY_INTENTS, "pdf", "codex", "install");
  intents = wantSkill(intents, "pdf", "trae", "install");
  intents = wantMcp(intents, "fs=codex", true, false);
  intents = wantVersion(intents, { operation: "pin", skill: "git", target: "codex" });
  const left = settleIntents(intents, [["skill:pdf", "pdf", "codex"], ["mcp:wanted", "fs", "codex"], ["version:git@codex", "git", "codex"], ["link", "x", "codex"]]);
  assert.deepEqual(left, { ...EMPTY_INTENTS, skills: { pdf: { targets: ["trae"], removes: [], choices: {} } } });
});

test("单个 Skill 的预览附带的登记项归到登记那一份，不算本人拨的", () => {
  const row = item("pdf@codex#pdf", "register", { target: "codex", defaultSelected: false });
  const wanted = distributionBatch("pdf", { targets: ["cursor"], removes: [], choices: {} }, preview("dp-1", [item("pdf@cursor", "install", { target: "cursor" }), row]));
  const register = registerBatch(preview("tr-1", [{ ...row, skill: "pdf" }]));
  assert.deepEqual(changesOf([wanted, register]).map((change) => [change.batch, change.intent]), [["skill:pdf", true], ["register", false]]);
});

test("没有任何手动操作时也会请求登记预览", () => {
  assert.deepEqual(planRequests(EMPTY_INTENTS, []).filter((request) => request.kind === "register"), [{ key: "register", kind: "register" }]);
});

test("登记项默认不勾，被拦的只说明原因、不算待执行", async () => {
  const register = registerBatch(preview("tr-1", [
    { ...item("pdf@codex#pdf", "register", { target: "codex", defaultSelected: false }), skill: "pdf" },
    { ...item("web@codex#web", "register", { target: "codex", status: "blocked", selectable: false, defaultSelected: false, reason: "是链接" }), skill: "web" },
  ]));
  const changes = changesOf([register]);
  assert.deepEqual(changes.map((change) => [change.name, change.source, change.intent, change.reason]), [["pdf", "register", false, undefined], ["web", "register", false, "是链接"]]);
  assert.deepEqual(changes.map(isParked), [false, true]);
  assert.deepEqual([...selectedIds(register, changes, none)], []);

  const sent = [];
  const outcome = await executeBatches([{ batch: register, wanted: new Set(["pdf@codex#pdf"]) }], {
    refresh: async (batch) => batch,
    confirm: async (batch, select, deselect) => {
      sent.push([batch.previewId, select, deselect]);
      return [{ id: "pdf@codex#pdf", result: "succeeded" }, { id: "web@codex#web", result: "skipped" }];
    },
  });
  assert.deepEqual(sent, [["tr-1", ["pdf@codex#pdf"], []]]);
  assert.deepEqual([outcome.succeeded, outcome.failures], [1, []]);
});

// —— 共享目录 ——

const readers = [["codex", "Codex"], ["cursor", "Cursor"], ["opencode", "OpenCode"]].map(([target, targetName]) => ({ target, targetName, agentId: `${target}:1`, hidden: target === "opencode" }));
const inShared = (id, action, extra = {}) => item(id, action, { path: "C:/.agents/skills/pdf", sharedRoot: true, affected: readers, ...extra });

test("写进共享目录的一项，带着全部受影响的工具，每个工具都能看到它", () => {
  const [change] = changesOf([distributionBatch("pdf", { targets: ["cursor"], removes: [], choices: {} }, preview("dp-1", [inShared("pdf@cursor", "install")]))]);
  assert.deepEqual(change.affected.map((tool) => tool.targetName), ["Codex", "Cursor", "OpenCode"]);
  assert.equal(affectsMany(change), true);
  assert.deepEqual(["cursor", "codex", "claudeCode"].map((target) => touches(change, target)), [true, true, false]);
  const [own] = changesOf([distributionBatch("pdf", { targets: ["codex"], removes: [], choices: {} }, preview("dp-2", [item("pdf@codex", "install")]))]);
  assert.equal(affectsMany(own), false);
  assert.deepEqual([touches(own, "codex"), touches(own, "cursor")], [true, false]);
});

test("几个工具同要一份共享的：只列一项、只写一次，写完两边的意图都算完成", async () => {
  const intents = wantSkill(wantSkill(EMPTY_INTENTS, "pdf", "cursor", "install"), "pdf", "codex", "install");
  const batch = distributionBatch("pdf", intents.skills.pdf, preview("dp-1", [
    inShared("pdf@cursor", "install"),
    inShared("pdf@codex", "install", { status: "skipped", selectable: false, defaultSelected: false, reason: "和 Cursor 共用共享目录，随那一项一起变更，不重复执行" }),
  ]));
  const changes = changesOf([batch]);
  assert.deepEqual(changes.map((change) => change.id), ["pdf@cursor"], "随别的项一起变更的不另占一行，也不说暂停");
  const outcome = await executeBatches([{ batch, wanted: selectedIds(batch, changes, none) }], {
    refresh: async (now) => now,
    confirm: async () => [{ id: "pdf@cursor", result: "succeeded" }, { id: "pdf@codex", result: "skipped" }],
  });
  assert.equal(outcome.succeeded, 1);
  assert.deepEqual(settleIntents(intents, outcome.done).skills, {});
});

test("维护 Skill 装进共享目录时，同样列出受影响的工具", () => {
  const batch = maintenanceBatch("maintenance", { targets: [], removes: [] }, preview("ms-1", [{ id: "m@codex", skill: "m", target: "codex", targetName: "Codex", path: "p", action: "update", cause: "", reason: null, fromVersion: "1", toVersion: "2", diff: null, selectable: true, defaultSelected: true, sharedRoot: true, affected: readers }]));
  assert.equal(affectsMany(batch.items[0]), true);
});

test("MCP 预览的说明进 hints，明文警告随行带上；勾选后才进 select", () => {
  const warned = mcpItem("fs@qoder.ide", "install", {
    notes: ["Qoder 还会被 Devin 读取"],
    warning: "将明文写入密钥到配置文件：env.API_KEY",
    defaultSelected: false,
  });
  const batch = mcpBatch("mcp:wanted", { targets: ["fs=qoder.ide"], removes: [] }, preview("mp-w", [warned]));
  const [change] = changesOf([batch]);
  assert.equal(change.warning, "将明文写入密钥到配置文件：env.API_KEY");
  assert.deepEqual(change.hints, [{ kind: "note", variants: [], message: "Qoder 还会被 Devin 读取" }]);
  assert.equal(exposes(change), true);
  assert.equal(exposes({ ...change, warning: undefined }), false);
  // 明文项后端默认不勾；本人勾选后执行时进 select，不勾选时既不在 select 也不在 deselect。
  assert.equal(change.defaultSelected, false);
  assert.equal(change.backendSelected, false);
  const ticked = { touched: { [change.key]: true }, choices: {} };
  assert.deepEqual([...selectedIds(batch, [change], ticked)], ["fs@qoder.ide"]);
  assert.deepEqual([...selectedIds(batch, [change], none)], []);
});
