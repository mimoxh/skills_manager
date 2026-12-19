import { execFileSync } from "node:child_process";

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
