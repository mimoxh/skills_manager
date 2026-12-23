---
name: verify-skills-manager
description: "Verify Skills Manager React UI in isolated Chrome on macOS when checking appearance persistence or the search palette in the Vite preview."
---

## Launch

Run from the checkout root with Node 22, npm and installed Google Chrome. Install once before parallel runs.

```sh
npm ci
npm install --prefix .temp/verify --no-audit playwright-core@1.65.2
V=.agents/skills/verify-skills-manager
"$V/run.mjs" doctor
```

Each command starts this checkout's Vite config via createServer, disables HMR, uses a private cache and takes the first free loopback port from 5173. Unlike manual npm run dev (strict 5173), concurrent runs can coexist. Each opens headless Chrome with a disposable profile, empty context and light system preference. No seed, login or migration. Only same-origin page requests are allowed.

The primary product is Windows Tauri (npm run desktop:dev). This preview exercises actual React controls without a native bridge. Never start the desktop build against personal Agent directories. Rust scans, hub writes, updates, CLI, stdio MCP and native WebView behavior require separate isolated native verification.

## Doctor

Run `"$V/run.mjs" doctor` first on trouble. Every journey repeats this read-only gate on its own server. Require the bound origin, Skills Manager title, actionable 设置 navigation (trial click), empty storage, light rendering and default indigo accent. Wait for PASS after teardown. Inspect events on failure.

## Drive

Read [the map](features/README.md). Run `"$V/run.mjs" mode`, `"$V/run.mjs" palette` or `"$V/run.mjs" search`. Use Playwright visible controls at every mapped entry. Never inject state or fake IPC.

## Evidence

Keep the printed .temp/proof/<task>-<unique>/ directory. Pair events.jsonl locator records with doctor.png, intermediate PNGs and end.png. Inspect before/after rendering and compare stored values and root attributes across reload. Check errors and blocked requests before claiming coverage. A skipped entry or missing prerequisite fails that journey. Mock only at existing external boundaries. Data-dependent flows (approvals, change center, MCP, migration) run against a synthetic backend instead: `npm run build && npm run test:ui:browser`.

## Cleanup

On success or exceptions the runner closes its Chrome and Vite handles and removes its cache in finally. Allow shutdown to finish. Never kill by name. Check the closed event and retained screenshots. Dependency installs and proof stay outside disposable state.

## Helpers

Edit only .agents/skills/verify-skills-manager. Run `"$V/sync"` to replace the generated Claude directory (including removing stale files), then `"$V/sync" --check` for Ruby YAML parsing, executable checks and recursive comparison. Force-add new files under the ignored .claude/skills/verify-skills-manager path explicitly. Use /maintain-verification-skill when updating coverage.
