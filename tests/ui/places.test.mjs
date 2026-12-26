// 一个 Skill 在每个工具里的真实状态：npm run test:ui
import assert from "node:assert/strict";
import test from "node:test";
import { copiesOf, installsStatus, placeText, placesOf, whereText } from "../../src/lib/places.ts";

const harness = (target, extra = {}) => ({ target, targetName: target, agentId: `${target}:1`, skillsPath: `C:/${target}`, supported: true, ...extra });
const copy = (skill, target, state, extra = {}) => ({ skill, target, targetName: target, agentId: `${target}:1`, path: `C:/${target}/${skill}`, state, reason: `原因 ${state}`, sameContent: true, ...extra });
const record = (skill, target) => ({ skill, target, targetName: target, agentId: `${target}:1`, version: "1.0.0", variant: "general", mode: "follow", method: "copy" });
const wb = (installs, extra = {}) => ({ data: { installs }, changes: [], loading: false, readErrors: [], ...extra });
const listing = (extra) => ({ harnesses: [harness("claudeCode"), harness("cursor")], installs: [], updateSuggestions: [], localCopies: [], ...extra });
const none = new Map();

test("每种状态都如实显示，只有目录里真没有才叫未安装", () => {
  const expected = {
    registrable: "已安装，未登记",
    linked: "已安装（链接）",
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
  assert.equal(placeText(claude), "已安装（链接，内容不同）");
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
  assert.equal(whereText(at({ localCopies: [copy("pdf", "claudeCode", "linked")] }), ready), "已安装（链接）");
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

test("按工具统计没有登记的副本，已有安装记录的不重复算", () => {
  const data = listing({ installs: [record("pdf", "claudeCode")], localCopies: [copy("pdf", "claudeCode", "renamed"), copy("sql", "claudeCode", "linked"), copy("sql", "claudeCode", "renamed"), copy("web", "cursor", "linked")] });
  assert.deepEqual(copiesOf(data, "claudeCode:1"), ["sql"]);
  assert.deepEqual(copiesOf(data, "cursor:1"), ["web"]);
  assert.deepEqual(copiesOf(null, "cursor:1"), []);
});
