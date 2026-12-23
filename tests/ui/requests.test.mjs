// 批准前看到的内容必须完整、真实：npm run test:ui
import assert from "node:assert/strict";
import test from "node:test";
import { contentFiles, requestComparisons, requestDelta } from "../../src/lib/requests.ts";

const words = (list) => list.map((word) => word.text);

test("只列将要执行的项，命令前后都不省略", () => {
  const request = {
    preview: {
      selected: ["fs@codex"],
      items: [
        { id: "fs@codex", cause: "fs 的启动参数变了", configPath: "C:/x/config.toml", launch: {
          before: { command: "npx", args: ["-y", "fs", "C:/Notes"] },
          after: { command: "npx", args: ["-y", "fs", "C:/Users", "--allow-write"], env: { KEY: "<secret:env.KEY>" } },
        } },
        { id: "other@codex", launch: { before: null, after: { command: "未勾选" } } },
      ],
    },
  };
  const [only, ...rest] = requestComparisons(request);
  assert.equal(rest.length, 0);
  assert.deepEqual(words(only.before), ["npx", "-y", "fs", "C:/Notes"]);
  assert.deepEqual(words(only.after), ["npx", "-y", "fs", "C:/Users", "--allow-write", "KEY=<secret:env.KEY>"]);
  assert.equal(only.where, "C:/x/config.toml");
  assert.deepEqual(requestDelta(request), { removed: ["C:/Notes"], added: ["C:/Users", "--allow-write", "KEY=<secret:env.KEY>"] });
});

test("导入申请列出权限声明前后内容和变化的脚本", () => {
  const request = {
    preview: {
      contentChanges: [{
        skill: "k8s", variant: "general", version: "1.5.0", newSkill: false, fileCount: 4,
        permissions: { before: { "allowed-tools": "Read" }, after: { "allowed-tools": "Read, Bash" } },
        files: [
          { path: "SKILL.md", change: "modified", executable: false, size: 1 },
          { path: "a.md", change: "unchanged", executable: false, size: 1 },
          { path: "old.sh", change: "removed", executable: true, size: 1 },
          { path: "x.sh", change: "added", executable: true, size: 1 },
        ],
      }],
    },
  };
  const [permission] = requestComparisons(request);
  assert.equal(permission.label, "k8s 1.5.0 的权限声明");
  assert.deepEqual(words(permission.before), ["allowed-tools: Read"]);
  assert.deepEqual(words(permission.after), ["allowed-tools: Read, Bash"]);
  assert.deepEqual(requestDelta(request).added, ["allowed-tools: Read, Bash", "old.sh", "x.sh"]);
  assert.deepEqual(contentFiles(request.preview.contentChanges[0]).map((file) => file.mark + file.path), ["+x.sh", "~SKILL.md", "-old.sh", " a.md"]);
});
