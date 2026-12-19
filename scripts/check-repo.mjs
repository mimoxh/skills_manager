import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";

const tracked = execFileSync("git", ["ls-files", "-z"], { encoding: "utf8" })
  .split("\0").filter(Boolean);

function fail(file, fix) {
  console.error(`${JSON.stringify(file)}: ${fix}`);
  process.exitCode = 1;
}

for (const file of tracked) {
  if (/\.(exe|zip)$/i.test(file)) {
    fail(file, "Use git rm --cached for this build output. Keep portable packages in release/ outside Git.");
  }
}

const { version } = JSON.parse(readFileSync("package.json", "utf8"));
for (const file of tracked) {
  if (/(^|\/)README[^/]*\.md$/i.test(file)) {
    const text = readFileSync(file, "utf8");
    for (const match of text.matchAll(/SkillsManager-v(\d[^\s/`]*?)-windows-portable\.zip/g)) {
      const label = match[1];
      if (label !== version) {
        const line = text.slice(0, match.index).split("\n").length;
        fail(file, `Line ${line}: stale portable version ${label} (package.json has ${version}). Use SkillsManager-v<VERSION>-windows-portable.zip.`);
      }
    }
  }
  if (file.endsWith("/Sidebar.tsx") && /sidebar-logo-badge["']\s*>\s*v?\d+\.\d+\.\d+/.test(readFileSync(file, "utf8"))) {
    fail(file, "Use v{__APP_VERSION__} in the sidebar badge. Vite reads package.json.");
  }
}
