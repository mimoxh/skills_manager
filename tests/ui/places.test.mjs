// 一个 Skill 在每个工具里的真实状态：npm run test:ui
import assert from "node:assert/strict";
import test from "node:test";
import { cardText, installsStatus, outsideText, placeText, placesOf, readonlyGroups, skillsIn, unmanagedSkills, whereText } from "../../src/lib/places.ts";

const root = (id, kind = "own") => ({ rootId: id, path: `C:/${id}`, kind, priority: 1, verified: "实测" });
const counts = (extra = {}) => ({ total: 0, direct: 0, shared: 0, foreign: 0, unmanaged: 0, system: 0, builtin: 0, ...extra });
const harness = (target, extra = {}) => ({ target, targetName: target, agentId: `${target}:1`, skillsPath: `C:/${target}`, supported: true, writable: true, isolated: false, installStrategy: "own", readRoots: [root(target)], counts: counts(), skills: [], ...extra });
const copy = (skill, target, state, extra = {}) => ({ skill, target, targetName: target, agentId: `${target}:1`, rootId: target, inLibrary: state !== "unmanaged", takenOver: false, path: `C:/${target}/${skill}`, state, reason: `原因 ${state}`, sameContent: true, ...extra });
const record = (skill, target) => ({ skill, target, targetName: target, agentId: `${target}:1`, rootId: target, path: `C:/${target}/${skill}`, version: "1.0.0", variant: "general", mode: "follow", method: "copy" });
const wb = (installs, extra = {}) => ({ data: { installs }, changes: [], loading: false, readErrors: [], ...extra });
const listing = (extra) => ({ harnesses: [harness("claudeCode"), harness("cursor")], installs: [], updateSuggestions: [], localCopies: [], readonlyCopies: [], roots: [], notices: [], ...extra });
const none = new Map();

test("每种状态都如实显示，只有目录里真没有才叫未安装", () => {
  const expected = {
    registrable: "已安装，未登记",
    linked: "外部链接，只读",
    renamed: "已安装（异名）",
    modified: "已安装（内容不同）",
    unreadable: "目录里有，但读不出来",
  };
  for (const [state, text] of Object.entries(expected)) {
    const [claude, cursor] = placesOf("pdf", wb(listing({ localCopies: [copy("pdf", "claudeCode", state)] })), none);
    assert.equal(claude.state, state);
    assert.equal(placeText(claude), text);
    assert.equal(claude.copy.reason, `原因 ${state}`);
    assert.equal(cursor.state, "absent");
    assert.equal(placeText(cursor), "未安装");
  }
});

test("链接副本的内容和资源库不同时要说出来", () => {
  const [claude] = placesOf("pdf", wb(listing({ localCopies: [copy("pdf", "claudeCode", "linked", { sameContent: false })] })), none);
  assert.equal(placeText(claude), "外部链接，内容不同");
});

test("有安装记录的一律算已管理；同一工具里有多份时先看最接近可用的那份", () => {
  const managed = placesOf("pdf", wb(listing({ installs: [record("pdf", "claudeCode")], localCopies: [copy("pdf", "claudeCode", "renamed")] })), none)[0];
  assert.equal(managed.state, "managed");
  assert.equal(placeText(managed), "已管理");
  const several = listing({ localCopies: [copy("pdf", "claudeCode", "modified"), copy("pdf", "claudeCode", "registrable")] });
  assert.equal(placesOf("pdf", wb(several), none)[0].state, "registrable");
});

test("工具目录读不出来时说明原因，不说未安装", () => {
  const data = listing({ harnesses: [harness("claudeCode", { readError: "拒绝访问" }), harness("cursor")] });
  const [claude, cursor] = placesOf("pdf", wb(data), new Map([["cursor", "配置损坏"]]));
  assert.deepEqual([claude.state, claude.broken, placeText(claude)], ["broken", "拒绝访问", "读取失败"]);
  assert.deepEqual([cursor.state, cursor.broken], ["broken", "配置损坏"]);
});

test("没读完或读取失败都不能当成未安装", () => {
  assert.deepEqual(installsStatus(wb(null, { loading: true })), { state: "loading" });
  assert.deepEqual(installsStatus(wb(null, { readErrors: ["资源库读取失败：x", "安装记录读取失败：文件损坏"] })), { state: "failed", reason: "安装记录读取失败：文件损坏" });
  assert.deepEqual(installsStatus(wb(listing())), { state: "ready" });
  assert.equal(whereText([], installsStatus(wb(null, { loading: true }))), "正在读取…");
  assert.equal(whereText([], installsStatus(wb(null))), "读取失败");
});

test("列表里一眼能看出装在哪、是不是由资源库管理", () => {
  const ready = { state: "ready" };
  const at = (extra) => placesOf("pdf", wb(listing(extra)), none);
  assert.equal(whereText(at({}), ready), "未安装");
  assert.equal(whereText(at({ localCopies: [copy("pdf", "claudeCode", "linked")] }), ready), "外部链接，只读");
  assert.equal(whereText(at({ localCopies: [copy("pdf", "claudeCode", "linked"), copy("pdf", "cursor", "registrable")] }), ready), "已安装，未登记");
  assert.equal(whereText(at({ installs: [record("pdf", "claudeCode")], localCopies: [copy("pdf", "cursor", "linked")] }), ready), "", "有已管理的就只显示图标");
  const broken = placesOf("pdf", wb(listing()), new Map([["claudeCode", "坏了"], ["cursor", "坏了"]]));
  assert.equal(whereText(broken, ready), "读取失败");
  const partly = placesOf("pdf", wb(listing()), new Map([["cursor", "坏了"]]));
  assert.equal(whereText(partly, ready), "部分工具读取失败");
});

test("登记项单独给出，不会被当成安装或更新", () => {
  const register = { name: "pdf", target: "claudeCode", action: "register", source: "register", selectable: true, path: "C:/claudeCode/pdf" };
  const update = { name: "pdf", target: "cursor", action: "update", source: "version", selectable: true };
  const [claude, cursor] = placesOf("pdf", wb(listing({ localCopies: [copy("pdf", "claudeCode", "registrable")] }), { changes: [register, update] }), none);
  assert.equal(claude.change, undefined);
  assert.equal(claude.register, register);
  assert.equal(cursor.change, update);
});

// —— 共享目录与多目录工具 ——

/** Codex 与 Cursor 读共享目录；OpenCode 还读 Claude Code 的目录；MiMo 是应用内置；Bot 彼此隔离。 */
const shared = root("shared", "shared");
const machine = (extra = {}) => listing({
  harnesses: [
    harness("claudeCode"),
    harness("codex", { installStrategy: "shared", readRoots: [root("codex"), shared, root("codex/.system", "system")] }),
    harness("cursor", { installStrategy: "shared", readRoots: [root("cursor"), shared] }),
    harness("opencode", { installStrategy: "shared", readRoots: [root("opencode"), root("claudeCode", "foreign"), shared] }),
    harness("xiaomiMimo", { supported: false, writable: false, readRoots: [root("engine", "builtin")], counts: counts({ builtin: 2 }) }),
    harness("orcaBots", { targetName: "Orca Bot: bot", supported: false, writable: false, isolated: true, counts: counts({ total: 1, direct: 1 }) }),
  ],
  ...extra,
});
const at = (skill, data, target, changes = []) => placesOf(skill, wb(data, { changes }), none).find((place) => place.harness.target === target);

test("装在共享目录里的，每个读取它的工具都算已管理", () => {
  const data = machine({ installs: [record("pdf", "shared")] });
  for (const target of ["codex", "cursor", "opencode"]) {
    const place = at("pdf", data, target);
    assert.equal(place.state, "managed", target);
    assert.equal(place.from, "shared");
    assert.equal(placeText(place), "已管理（共享目录）");
  }
  assert.equal(at("pdf", data, "claudeCode").state, "absent");
  const update = { name: "pdf", target: "shared", action: "update", source: "version", selectable: true };
  assert.equal(at("pdf", data, "cursor", [update]).change, update, "共享目录的更新对每个工具都要看得到");
});

test("自己目录里的先于共享目录；读别家目录的只说来自哪里", () => {
  const both = machine({ installs: [record("pdf", "shared")], localCopies: [copy("pdf", "codex", "modified")] });
  assert.equal(at("pdf", both, "codex").state, "modified", "自己目录里那份才是它实际在用的");
  assert.equal(at("pdf", both, "cursor").state, "managed");
  const install = { name: "pdf", target: "codex", action: "install", source: "skill", selectable: true, sharedRoot: true, affected: ["codex", "cursor"].map((target) => ({ target })) };
  const own = machine({ installs: [record("pdf", "cursor")] });
  assert.equal(at("pdf", own, "codex", [install]).change, install);
  assert.equal(at("pdf", own, "cursor", [install]).change, undefined, "自己目录里有单独一份的，不受共享目录里的安装影响");
  const foreign = machine({ installs: [record("sql", "claudeCode")] });
  const place = at("sql", foreign, "opencode");
  assert.equal(place.from, "foreign");
  assert.equal(place.state, "foreign");
  assert.equal(placeText(place), "可用（来自其他工具的目录）");
  assert.equal(place.record, undefined, "别家的安装不能从这里更新或移除");
});

test("只读的内置应用和 Bot 不出现在可安装的位置里", () => {
  const targets = placesOf("pdf", wb(machine()), none).map((place) => place.harness.target);
  assert.deepEqual(targets, ["claudeCode", "codex", "cursor", "opencode"]);
});

test("工具里的清单和数量用同一份数据，内置的不混进来", () => {
  const data = machine({
    installs: [record("pdf", "shared")],
    localCopies: [copy("plain-words", "shared", "unmanaged"), copy("own", "codex", "registrable")],
    readonlyCopies: [copy("system-1", "codex", "system", { path: "C:/codex/.system/system-1" })],
  });
  const codex = { ...data.harnesses[1], counts: counts({ total: 3, direct: 1, shared: 2, unmanaged: 1, system: 1 }), skills: ["C:/codex/own", "C:/shared/pdf", "C:/shared/plain-words"] };
  assert.deepEqual(skillsIn(data, codex).map((item) => [item.skill, item.state, item.from]), [["own", "registrable", "own"], ["pdf", "managed", "shared"], ["plain-words", "unmanaged", "shared"]]);
});

test("有资源库之外的内容时，绝不说和资源库一致", () => {
  const card = (extra, rows = {}) => cardText(machine(rows), harness("codex", { readRoots: [root("codex"), shared], ...extra }));
  assert.deepEqual(card({ counts: counts({ total: 2, shared: 2, unmanaged: 1 }), skills: ["C:/shared/pdf", "C:/shared/x"] }, { installs: [record("pdf", "shared")], localCopies: [copy("x", "shared", "unmanaged")] }), { text: "1 个 Skill 未接管", act: "adopt" });
  assert.deepEqual(card({ counts: counts({ total: 1 }), skills: ["C:/shared/pdf"] }, { localCopies: [copy("pdf", "shared", "registrable")] }), { text: "1 个 Skill 没有登记，不由资源库管理", act: "adopt" });
  assert.deepEqual(card({ counts: counts({ total: 1 }), skills: ["C:/codex/pdf"] }, { localCopies: [copy("pdf", "codex", "linked")] }), { text: "1 个是外部链接，只读显示" });
  assert.deepEqual(card({ counts: counts({ total: 1, shared: 1 }), skills: ["C:/shared/pdf"] }, { installs: [record("pdf", "shared")] }), { text: "和资源库一致" });
  assert.deepEqual(card({}), { text: "这里还没有 Skill" });
});

test("未接管的按名称合并，写明在哪些目录；只读的另成一组", () => {
  const data = machine({
    localCopies: [copy("x", "shared", "unmanaged", { targetName: "共享目录" }), copy("x", "claudeCode", "unmanaged", { targetName: "Claude Code" }), copy("pdf", "claudeCode", "linked")],
    readonlyCopies: [copy("system-1", "codex", "system", { targetName: "Codex" }), copy("engine-1", "xiaomiMimo", "builtin", { targetName: "小米 MiMo 桌面版" }), copy("engine-2", "xiaomiMimo", "builtin", { targetName: "小米 MiMo 桌面版" }), copy("bot-skill", "orcaBots", "isolated", { targetName: "Orca Bot: bot", agentId: "bot" }), copy("other", "claudeCode", "foreign")],
  });
  assert.deepEqual(unmanagedSkills(data).map((item) => [item.skill, item.where]), [["x", ["共享目录", "Claude Code"]]]);
  assert.deepEqual(readonlyGroups(data).map((group) => [group.name, group.kind, group.copies.length]), [["Codex", "system", 1], ["小米 MiMo 桌面版", "builtin", 2], ["Orca Bot: bot", "isolated", 1]]);
  assert.deepEqual(unmanagedSkills(null), []);
  assert.equal(outsideText(data), "1 个 Skill 未接管，1 个是外部链接，只读显示；在 Skills 页可以看到原因。");
  assert.equal(outsideText(machine({ installs: [record("pdf", "shared")] })), "");
});
