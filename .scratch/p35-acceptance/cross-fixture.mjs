// 跨机合成数据互测：两台机器各自用同一份合成内容入库，比较修订指纹。
// 只用 Node 标准库；只在传入的新目录里读写；不联网、不同步、不碰真实 Harness。
// 用法：node cross-fixture.mjs <skill-sync-manager 程序> <不存在的新目录> [期望结果.json]
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";

const [bin, rootArg, expectedFile] = process.argv.slice(2);
if (!bin || !rootArg) { console.error("用法：node cross-fixture.mjs <程序> <新目录> [期望结果.json]"); process.exit(2); }
if (fs.existsSync(rootArg)) { console.error("目录已存在，请换一个新目录：" + rootArg); process.exit(2); }
fs.mkdirSync(rootArg, { recursive: true });
const base = fs.realpathSync.native(rootArg);
// root 是隔离根；home 充当本机用户目录，两者并列。程序拒绝包含用户目录的隔离根，
// macOS/Linux 又按 HOME 认定用户目录，所以 HOME 不能放在 root 里。
const root = path.join(base, "iso"), home = path.join(base, "host-home");
for (const dir of ["data", "hub", "src", "tmp", "secrets", "home/.cursor", "home/.config"])
  fs.mkdirSync(path.join(root, dir), { recursive: true });
for (const dir of ["AppData/Roaming", "AppData/Local"]) fs.mkdirSync(path.join(home, dir), { recursive: true });
fs.writeFileSync(path.join(root, ".skills-manager-isolation"), "");
const skillsPath = path.join(root, "home", ".cursor", "skills");
fs.writeFileSync(path.join(root, "data", "state.json"), JSON.stringify({
  agents: [{ id: `cursor:${skillsPath}`, name: "Cursor", type: "cursor", skillsPath }] }));

const tmp = path.join(root, "tmp");
const env = { SKILLS_MANAGER_ISOLATION_ROOT: root, HOME: home, USERPROFILE: home, TMPDIR: tmp, TEMP: tmp, TMP: tmp,
  APPDATA: path.join(home, "AppData", "Roaming"), LOCALAPPDATA: path.join(home, "AppData", "Local"),
  PATH: process.platform === "win32" ? `${process.env.SystemRoot}\\System32` : "/usr/bin:/bin" };
if (process.platform === "win32") env.SystemRoot = process.env.SystemRoot;

function cli(...args) {
  const out = spawnSync(path.resolve(bin), args, { env, cwd: root, encoding: "utf8", timeout: 60000, windowsHide: true });
  if (out.status !== 0) throw new Error(`${args[0]} 失败（${out.status}）：${out.stderr || out.stdout || out.error}`);
  return JSON.parse(out.stdout);
}
function confirmed(...args) {
  const first = cli(...args);
  const code = first.confirmation?.code;
  return code ? cli(...args, "--confirm-code", code) : first;
}

const migration = cli("migration-preview", "--json");
confirmed("migration-confirm", "--preview-id", migration.previewId, "--json");

const md = (name, text) => `---\nname: ${name}\ndescription: 合成数据 ${name}\nversion: "1.0.0"\n---\n\n${text}\n`;
// 覆盖：纯文本、中文与空格文件名、CRLF 原样保留、二进制、嵌套目录、空文件。
const samples = {
  "synthetic-plain": { "SKILL.md": md("synthetic-plain", "正文。") },
  "synthetic-unicode": { "SKILL.md": md("synthetic-unicode", "正文。"), "references/说明 文档.md": "中文内容\n", "references/a/b/c.txt": "nested\n" },
  "synthetic-crlf": { "SKILL.md": md("synthetic-crlf", "正文。"), "references/crlf.txt": "one\r\ntwo\r\n", "references/empty.txt": "" },
  "synthetic-binary": { "SKILL.md": md("synthetic-binary", "正文。"), "assets/bytes.bin": Buffer.from(Array.from({ length: 256 }, (_, i) => i)) },
};
const revisions = {};
for (const [name, files] of Object.entries(samples)) {
  for (const [rel, body] of Object.entries(files)) {
    const file = path.join(root, "src", name, ...rel.split("/"));
    fs.mkdirSync(path.dirname(file), { recursive: true });
    fs.writeFileSync(file, body);
  }
  const added = confirmed("library-add", path.join(root, "src", name), "--json");
  if (!/^sha256:[0-9a-f]{64}$/.test(added.revision ?? "")) throw new Error(`${name} 没有入库：${JSON.stringify(added)}`);
  revisions[name] = added.revision;
}
const listed = cli("library-list", "--json").skills.map((skill) => skill.name).sort();
const names = Object.keys(samples).sort();
if (JSON.stringify(listed) !== JSON.stringify(names)) throw new Error("资源库清单不符：" + listed);

console.log(JSON.stringify({ revisions }, null, 2));
if (expectedFile) {
  const expected = JSON.parse(fs.readFileSync(expectedFile, "utf8")).revisions;
  const wrong = names.filter((name) => expected[name] !== revisions[name]);
  console.error(wrong.length ? "与期望不同：" + wrong.join("、") : `与期望一致：${names.length} 项`);
  process.exit(wrong.length ? 1 : 0);
}
