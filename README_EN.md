# Skills Manager

[中文文档](README.md)

Skills Manager is a local Windows desktop tool for managing Agent Skills and MCP server configuration across multiple AI clients. Skills and MCP servers go into a library first, and you choose which harnesses on this computer receive them. Every write is previewed, so you no longer copy folders or edit config files by hand.

<p align="center">
  <img src="assets/preview-overview.png" alt="Skills Manager workbench: changes awaiting approval, items that need attention, and where the library is installed" width="900" />
</p>

<p align="center"><sub>Synthetic demo data</sub> · <a href="assets/SCREENSHOTS.en.md">More screenshots →</a></p>

## Features

- **Workbench:** the first page shows changes awaiting approval and items that need attention: sync conflicts, possibly sensitive content, AI classification reviews, MCP values to fill in, and local edits. Each item disappears once handled. A diagram shows which tools the library is installed in.
- **Change center:** opens from the title bar. Switches on every page only record the state you want; they are listed here together with the detected installs, updates and removals, each with its reason, file differences and launch command, and run only when ticked. Removals are never ticked by default, and when several sources target one directory you pick one.
- **Search:** `Ctrl/⌘ + K` finds skills, tools and MCP servers, or runs low-risk commands.
- **Skills library:** categories open in the navigation, with the list and details side by side. Folders, ZIP files and Git URLs share one Import entry, and skills already present in a harness can be taken over. Every skill keeps its variants, versions, origin and verification records, and you can change the recommended version, pin, roll back, or restore from the trash.
- **Harness management:** auto-detects 19 presets: Codex, Claude, Claude Code, Claude Desktop Cowork, Cursor, Trae, OpenCode, Cherry Studio, Antigravity, Devin CLI, MiMo Code, Xiaomi MiMo desktop, Alma, Qoder, Qoder CN, DSH, Orca Bot, Hermes, and Kiro (see [Skills directories](#skills-directories)). Each harness has a card, and only detected or manually added ones are shown. Other presets are under Add tool, and custom harnesses are supported. Tick categories on the card and their skills keep showing up as changes.
- **MCP library:** import servers from harnesses on this computer or paste JSON, choose the harnesses for each server, and confirm after previewing the launch command. Supports `stdio`, `http` and `sse`. Secrets stay in the system keychain.
- **Multi-device sync:** syncs the library through your own S3 bucket, with optional client-side encryption. A conflict pauses only the item involved. Harness settings and install records stay on each device.
- **External agents (MCP server and CLI):** a built-in stdio MCP server (`SkillsManager.exe mcp`) and command line, plus five maintenance Skills that teach agents to use them safely. Changes that involve executable files, MCP launch commands or permissions can only be approved by you in the desktop app. MCP launch arguments of unknown purpose are masked in external output.
- **App self-update:** on Windows, **设置 → 关于与更新** (Settings → About and updates) checks for a new version, shows release notes and installs it. The download must match the published SHA-256; a missing or different checksum is refused. On macOS the app only opens the releases page.
- **Appearance:** light by default; you can fix dark mode or follow the system, and pick one of four accent colors.

## Tech Stack

- Frontend: React, TypeScript, Vite
- Desktop shell: Tauri 2
- Backend: Rust
- Data handling: local files; sync uses S3-compatible storage

## Development

Install dependencies:

```powershell
npm install
```

Run the Vite web development server:

```powershell
npm run dev
```

Run the Tauri desktop app in development mode:

```powershell
npm run desktop:dev
```

Build the Tauri app:

```powershell
npm run native:build
```

### Where data lives

The library and local records are kept in the data directory. The desktop app no longer manages the old Skills hub (`skills/` beside `SkillsManager.exe`). Migration leaves it as it was. The CLI commands `install` and `uninstall` and the MCP tools `install_skill` and `uninstall_skill` keep their names but no longer change it (see "Confirming changes from the CLI and MCP"). The old repository catalog, the "no full coverage needed" marks and exemptions are gone: their data stays on disk, is no longer used, and is never deleted.

To self-update, the portable version needs a program directory the current user can write to, so keep it out of protected folders such as `Program Files`.

Run Rust tests:

```powershell
npm run test:rust
```

### Preset Harness auto-detection

Skills Manager detects preset Harnesses by read-only installation traces and never creates or modifies Harness directories during detection. The main list only contains Harnesses that were detected or added manually; undetected presets stay in the **添加** (Add) menu on the Harness page. If one preset directory is unreadable, only that preset is marked **abnormal** and the others still work.

The CLI exposes the same result through `harness-presets [--json]` (alias `presets`; add `--include-hidden` to list hidden ones too) and can add one of the presets with `add-agent <type> [--path <skills directory>]` (alias `add-harness`). The MCP tool `list_harness_presets` returns the same JSON. Empty names and skills paths are filled with defaults by the backend.

Any Harness you don't want to see can be hidden, preset or custom: choose **隐藏** (Hide) in the card menu, or run `hide-agent <id>` (alias `hide-harness`). A hidden Harness no longer appears in lists or distribution targets, takes no part in installs or sync, and does not come back on re-detection. Its directories, configuration, install records, tags, and verification records stay as they are. Turn on **显示已隐藏** (Show hidden) on the Harness page or run `unhide-agent <id>` (alias `unhide-harness`) to restore it. The hidden list stays on this computer.

Harness settings are local-only and never enter sync content: skills directories, MCP configuration locations, adapterConfig values, add/detection state, and other per-device Harness configuration are not synchronized.

| Preset | Windows default skills directory | macOS default skills directory (unverified) |
|---|---|---|
| Codex | `%USERPROFILE%\.codex\skills` | `~/.codex/skills` |
| Claude | `%APPDATA%\Claude\skills` | `~/Library/Application Support/Claude/skills` |
| Claude Code | `%USERPROFILE%\.claude\skills` | `~/.claude/skills` |
| Claude Desktop Cowork | `%LOCALAPPDATA%\Claude-3p\local-agent-mode-sessions\skills-plugin\<workspace>\<plugin>\skills` (plugin directory) | `~/Library/Application Support/Claude-3p/local-agent-mode-sessions/skills-plugin/<workspace>/<plugin>/skills` (plugin directory) |
| Cursor | `%USERPROFILE%\.cursor\skills` | `~/.cursor/skills` |
| Trae | `%USERPROFILE%\.trae\skills` | `~/.trae/skills` |
| OpenCode | `%XDG_CONFIG_HOME%\opencode\skills`, or `%USERPROFILE%\.config\opencode\skills` when unset | `$XDG_CONFIG_HOME/opencode/skills`, or `~/.config/opencode/skills` when unset |
| Cherry Studio | `%APPDATA%\CherryStudio\Data\Skills` | `~/Library/Application Support/CherryStudio/Data/Skills` |

#### Skills directories

Each Harness reads one or more directories in order; for the same name the earlier one wins. The counts on the cards, the workbench, and the Skills page all come from this table.

| Harness | Own directories (by priority) | Also reads | New installs go to |
|---|---|---|---|
| Codex | `$CODEX_HOME/skills`, default `~/.codex/skills` | `~/.agents/skills`; `.system` (built in, read-only) | Shared |
| Cursor | `~/.cursor/skills` | `~/.agents/skills` | Shared |
| OpenCode | `~/.config/opencode/skills` | `~/.claude/skills`, `~/.agents/skills` | Shared |
| Antigravity | `~/.gemini/config/skills`, `~/.gemini/antigravity-cli/skills`, `~/.gemini/skills` | `~/.agents/skills` | Shared |
| Devin CLI | Windows: `%APPDATA%\devin\skills`, `%APPDATA%\cognition\skills`; macOS: `~/.config/devin/skills`, `~/.config/cognition/skills` | `~/.agents/skills` | Shared |
| MiMo Code | `~/.config/mimocode/skills` | `~/.agents/skills` | Shared |
| DSH | `$DSH_HOME/skills`, default `~/.dsh/skills` | `~/.agents/skills` (movable with `DSH_AGENTS_HOME`) | Shared; its own directory when `DSH_AGENTS_HOME` points elsewhere |
| Claude Code | `$CLAUDE_CONFIG_DIR/skills`, default `~/.claude/skills` | — | Own |
| Alma | `~/.config/alma/skills` | `~/.claude/skills` | Own |
| Claude, Trae, Qoder, Qoder CN | See the table above; Qoder uses `~/.qoder/skills` and Qoder CN uses `~/.qoder-cn/skills` | — | Own |
| Hermes, Kiro | `%LOCALAPPDATA%\hermes\skills` or `~/.hermes/skills`; `~/.kiro/skills` | — | Own, only when the directory already exists |
| Xiaomi MiMo desktop | `%APPDATA%\Xiaomi MiMo\engine-config\skills` (app built-in) | — | Read-only: never written or taken over |
| Orca Bot: <name> | `~/.orca/bots/<name>/skills`, detected one by one | — | Read-only, isolated, never distributed |

- **Shared directory:** several Harnesses read `~/.agents/skills` directly. Installing to any of them writes the shared directory once. Install, update, and removal previews list every affected Harness (including hidden ones) through `sharedRoot` and `affected`, and the desktop app names them all before you confirm. If a Harness already has a separate copy with the same name in its own directory, that copy is used instead. If you change a Harness's skills directory, new installs go to the directory you chose.
- **Read-only content:** skills in `.system`, app built-ins, and Orca Bot skills are collapsed by default and left out of the main counts.
- **Devin on Windows:** Devin does not scan `~/.config/devin/skills`. If it has content, the app only shows a hint and never moves or deletes it.
- **Hermes and Kiro:** when only the desktop app is present and there is no local skills directory, the app only says so. It does not guess a path or create a directory.
- The Skills page lists local skills missing from the library as **未接管** (not taken over) with a takeover entry; nothing is imported automatically.

#### MCP configuration files

These are the default locations of each Harness's user-level MCP configuration. The write target is the name after `=` in `<server>=<target>`. The Qoder and Qoder CN IDE and CLI read separate files, so each has two targets.

| Harness | Write target | Windows | macOS | Format | State |
|---|---|---|---|---|---|
| Codex | `codex` | `%USERPROFILE%\.codex\config.toml` | `~/.codex/config.toml` | TOML | Writable |
| Claude Code | `claudeCode` | `%USERPROFILE%\.claude.json` | `~/.claude.json` | Strict JSON | Writable |
| Cursor | `cursor` | `%USERPROFILE%\.cursor\mcp.json` | `~/.cursor/mcp.json` | JSON | Writable |
| Trae | `trae` | `%APPDATA%\Trae\User\mcp.json` | `~/Library/Application Support/Trae/User/mcp.json` | JSON | Writable |
| OpenCode | `opencode` | `%USERPROFILE%\.config\opencode\opencode.json` or `opencode.jsonc` next to it | `~/.config/opencode/opencode.json` or `opencode.jsonc` next to it | JSONC | Writable |
| Antigravity | `antigravity` | `%USERPROFILE%\.gemini\config\mcp_config.json` | `~/.gemini/config/mcp_config.json` | JSON | Writable |
| Devin CLI | `devin` | `%APPDATA%\devin\mcp_config.json` | `~/.config/devin/mcp_config.json` | JSONC | Writable |
| MiMo Code | `mimocode` | `%USERPROFILE%\.config\mimocode\mimocode.jsonc`; also reads `mimocode.json` and `config.json` next to it | `~/.config/mimocode/mimocode.jsonc`; also reads `mimocode.json` and `config.json` next to it | JSONC | Writable |
| Alma | `alma` | `%USERPROFILE%\.config\alma\mcp.json` | `~/.config/alma/mcp.json` | Strict JSON | Writable |
| Qoder IDE | `qoder.ide` | `%USERPROFILE%\.qoder\mcp.json` | `~/.qoder/mcp.json` | JSON | Writable |
| Qoder CLI | `qoder.cli` | `%USERPROFILE%\.qoder\settings.json` | `~/.qoder/settings.json` | JSONC | Writable |
| Qoder CN IDE | `qoderCn.ide` | `%USERPROFILE%\.qoder-cn\mcp.json` | `~/.qoder-cn/mcp.json` | JSON | Writable |
| Qoder CN CLI | `qoderCn.cli` | `%USERPROFILE%\.qoder-cn\settings.json` | `~/.qoder-cn/settings.json` | JSONC | Writable |
| Kiro | `kiro` | `%USERPROFILE%\.kiro\settings\mcp.json` | `~/.kiro/settings/mcp.json` | JSON | Writable |
| DSH | — | `%USERPROFILE%\.dsh\cordis.patch.yml` | `~/.dsh/cordis.patch.yml` | YAML | Import only |
| Hermes | — | `%LOCALAPPDATA%\hermes\config.yaml` or `%USERPROFILE%\.hermes\config.yaml` | `~/.hermes/config.yaml` | YAML | Import only |
| Claude | — | `%APPDATA%\Claude\claude_desktop_config.json` | `~/Library/Application Support/Claude/claude_desktop_config.json` | JSON | Unverified: some Windows installs read another file, so it is neither read nor written yet |
| Xiaomi MiMo desktop | — | — | — | — | Unverified: it may share MiMo Code's file, so it is neither read nor written yet |
| Cherry Studio | — | — | — | The app's own database | Not supported |
| Claude Desktop Cowork | — | — | — | — | Not supported: it has no configuration of its own; use the Claude desktop app |
| Orca Bot | — | — | — | — | Not supported: use `orca bot tools` |

These locations follow `CODEX_HOME`, `CLAUDE_CONFIG_DIR`, `XDG_CONFIG_HOME` (OpenCode, MiMo Code), `MIMOCODE_HOME`, `QODER_CONFIG_DIR` and `QODERCN_CONFIG_DIR` (CLI), `KIRO_HOME`, `DSH_HOME`, and `HERMES_HOME` when they are set.

The locations come from each tool's official documentation, source code, or a local check. Trae's path comes from its official community. The international Qoder IDE path was checked on Windows only; macOS is unverified.

### Custom Harnesses

In addition to the built-in presets, any local Harness can be registered; `~/.agents/skills` is managed as the shared directory and cannot be registered as a custom Harness. A name and skills directory are enough to make it a skills distribution target; in that form it is not offered as an MCP write target. To write MCP configuration, `mcpConfigPath` and `mcpFormat` must be provided together. Supported formats are `generic`, `claude`, `codex`, `opencode`, and `trae`. Before writing, Skills Manager checks the existing file against the selected format: a missing or empty file can be created, but invalid syntax or service-section keys belonging to another MCP format make the write fail without changing the file. `generic` / `claude` / `trae` use the JSON `mcpServers` key, `opencode` uses the JSON/JSONC `mcp` key, and `codex` uses the TOML `mcp_servers` table.

A custom Harness directory must not duplicate any saved or detected Harness directory, including the hub. Hide it when you no longer use it: its settings, manual verification records, and files in the skills directory are all kept. Because the app cannot automatically launch or refresh an unknown Harness, verification is manual: the details view or CLI lists the steps, and a pass/fail result with an optional note can be recorded for all skills or for one installed skill. History remains local to the device.

CLI examples:

```powershell
# Add a custom Harness for skills distribution only
.\SkillsManager.exe add-agent custom --name "Acme Agent" --path "D:\tools\acme\skills"

# Add a custom Harness that is also an MCP write target
.\SkillsManager.exe add-agent custom --name "Acme Agent" --path "D:\tools\acme\skills" --mcp-config "D:\tools\acme\mcp.json" --mcp-format generic

# Print the machine-readable Harness list (type, skillsPath, supportsMcp)
.\SkillsManager.exe list-agents --json

# Edit the name, directory, or MCP settings; --no-mcp clears MCP settings
.\SkillsManager.exe edit-agent "<Agent ID copied from list-agents>" --name "Acme Agent v2"
.\SkillsManager.exe edit-agent "<Agent ID>" --mcp-config "D:\tools\acme\mcp.toml" --mcp-format codex

# Show manual verification steps and history, or record a result for an installed skill
.\SkillsManager.exe verify-harness "<Agent ID>"
.\SkillsManager.exe verify-harness "<Agent ID>" --skill "demo-skill" --result passed --note "Manual trigger succeeded"

# Hide and restore a Harness (preset or custom); files, configuration, and install records are kept
.\SkillsManager.exe hide-agent "<Agent ID>"
.\SkillsManager.exe list-agents --include-hidden
.\SkillsManager.exe unhide-agent "<Agent ID>"
```

The desktop Harness page provides the same capabilities: the custom form keeps the blank “do not write MCP” option; selecting a format makes the MCP configuration path required; custom Harness details include a **Manual verification** section.

### Running two instances on one computer

When running a second desktop instance on the same machine, give it its own data directory (otherwise both processes fight over one `state.json`):

```powershell
$env:SKILLS_MANAGER_DATA_DIR="D:\tmp\skills-manager-device-b"
npm run desktop:dev
```

### Isolated runs (development and acceptance)

Set `SKILLS_MANAGER_ISOLATION_ROOT` to an absolute path and the desktop app, CLI and stdio MCP keep their data directory, Skills hub, home directory, every agent directory and MCP config, temp directory, WebView data and secrets inside it. Secrets never reach the OS keychain, self-update is disabled, and child processes inherit the isolated `HOME`, `USERPROFILE`, `APPDATA`, `LOCALAPPDATA` and temp directory; git ignores the system config and any host-supplied config, so no credential helper can reach the OS keychain. The root must be empty or carry a `.skills-manager-isolation` marker and must not overlap the real home or real agent directories, and must not itself be a link; if any path escapes it, the app refuses to start without writing files. Paths saved in the state file (including a local sync folder), paths that climb out with `..`, and directories that junctions or symlinks point outside count as escapes too. On macOS, WKWebView cannot keep its data inside the root, so the desktop app refuses to start in isolated mode; the CLI and stdio MCP are unaffected.

```powershell
$env:SKILLS_MANAGER_ISOLATION_ROOT="$env:TEMP\sm-iso-a"
.\SkillsManager.exe list-agents
.\SkillsManager.exe isolation-clean "$env:TEMP\sm-iso-a"   # removes only a marked isolation root
pwsh scripts/desktop-isolation-smoke.ps1                    # native desktop isolation smoke
```

Debug builds (the program started by `npm run desktop:dev`, `cargo run`, or `cargo test`) check at the very start of `main`: when `SKILLS_MANAGER_ISOLATION_ROOT` is not set and `HOME` equals the account's real home directory (taken from `getpwuid` on macOS/Linux rather than trusting `HOME`; on Windows any run without an isolation root counts as the real home), the program refuses to run and exits with code 2, `--help` included. Set an isolation root or point `HOME` and friends at a temporary directory; to use the real home on purpose, set `SKILLS_MANAGER_DEV_ALLOW_REAL_HOME=1` explicitly. Release builds are unaffected.

### Legacy data backup and migration preview

- When the desktop app starts with legacy data (a `state.json` in the data directory or skills in the hub) and the new library is not initialized yet, it first creates a complete backup in `<data directory>\migration\backups\<timestamp>-<id>\` (`data/`, `hub/` and `manifest.json` with per-file sha256 checksums and MCP config references; MCP configs are referenced by path and digest, never copied), then shows a migration preview. Skill-internal symlinks are backed up as links with their original targets and carried unchanged into the migrated revision (never followed), so fingerprints match `library-add`; manifest symlinks that stay inside the skill are followed like `library-add`; ones pointing outside the skill are listed as unrecognized and never followed; top-level hub entries that are symlinks are listed as "linked skill, not migrated" with the link target and a hint to import it through `library-scan` / `library-import`; they are not followed; the above describes macOS/Linux. On Windows, links inside a skill that stay within that skill (symlinks or junctions) are copied as plain files with the same content before migration; the preview marks each one (`materializedLinks` in JSON) and the original links in the old hub are left untouched. If a skill contains a link that leaves the skill directory, forms a cycle, has a missing target, points into `.git`, or expands beyond 10,000 entries or 512 MB, that skill is listed as unrecognized with the offending link, is not migrated and its originals are not changed; other skills still migrate. Rollback moves links that are still in place back as they were and recreates deleted ones; safe links that cannot be recreated for lack of permission are restored as plain files and listed, and any other link that cannot be recreated aborts the rollback without changing current data.
- The preview maps legacy skills to Skill / variant / version / revision (byte-identical legacy copies merge into one revision by fingerprint), legacy skill tags to locked categories, keeps agent tags as local-only Harness tags (not linked to categories), and lists unrecognized items (kept as-is in the backup, never silently dropped).
- Skills with the same title but different content are not merged automatically. They are listed as pending groups. In each group, the first member by smallest legacy directory name is the anchor and fixed as the Skill's general variant; every remaining member is chosen individually: `history` (a historical version under the anchor's general variant), `variant` (a new variant of the same Skill), or `separate` (an independent Skill). The desktop preview shows member sources and line-level diffs with one choice per member; the CLI uses `--decide <legacy dir>=<history|variant|separate>` (repeatable). The old per-group form is rejected with a hint for the new form.
- Confirming the migration is a one-time initialization: click "Confirm migration" in the desktop preview, or run `migration-confirm --preview-id <id> [--decide <legacy dir>=<history|variant|separate>] [--json]`. The new library is created at `<data directory>\library\`, and local Harness tags at `<data directory>\harness-tags.json`; migration runs only once and repeated confirmation does not migrate again. Use `migration-status [--json]` to check initialization, whether a preview is needed, and the source backup.
- Unchanged legacy data reuses the existing complete backup instead of backing up again; if the backup fails, no preview is produced and the reason is shown. "Cancel and quit" leaves legacy data, the old hub and every Harness directory and config byte-identical; preview and confirmation never upload anything.
- Before migration (legacy data present, new library not initialized) every CLI command except `migration-preview`, `migration-confirm`, `migration-status`, `migration-rollback`, `isolation-clean` and help (`--help`/`-h`/`help`) exits non-zero with a hint to finish migration first and changes nothing; the stdio MCP server answers initialize and tools/list but every tool call returns an error until migration is done and the server is restarted.
- Fresh installs (no legacy data) initialize an empty library automatically on the first ordinary command or desktop launch; no migration is needed and no rollback is offered. The backup and fingerprint exclude the new version's own local files: `catalog-index.sqlite` (including `-wal`/`-shm`), `harness-verifications.json`, `library-mcp-local.json`, the pending takeover registrations `harness-takeovers.json`, the new-version sync config `library-sync.json`, lock `library-sync.lock`, and pending-upload queue `library-sync-queue.json`, the drafts directory `drafts/`, the machine-local install records `library-installs.json`, the variant verification run directory `verification/`, the machine-local edit state and backups `local-edits/`, the maintenance Skill install records `maintenance-skills.json`, the MCP distribution write records `library-mcp-installs.json`, and the encrypted backups of tool configuration `mcp-config-backups/`.
- Rollback: use **设置 → 高级 → 旧版数据** (Settings → Advanced → Legacy data) in the desktop app to request rollback and restart, or run `migration-rollback [--yes] [--json]`. Without `--yes` it only shows the plan and writes nothing; with `--yes` it restores legacy data and the old hub from the backup. Rollback never changes a Harness: the plan (CLI and desktop confirmation) first lists the skills and MCP entries the new version wrote to each Harness, and the CLI prints the matching uninstall commands, so uninstall them before rolling back. This is a reminder, not a gate; if you roll back anyway, the install records leave with the library and any remaining copies, dangling links and MCP entries must be cleaned up by hand. The JSON fields are `harnessInstalls` and `mcpWrites`; install records that cannot be read are listed in `unreadableRecords`. The new library and local Harness tags move into a rollback archive under `<data directory>\migration\rollbacks\` and the library is marked uninitialized. If any step fails, moves are undone in reverse order. Backups and rollback archives are never cleaned automatically; delete them yourself when they are no longer needed.

### Multi-revision library

- The library stores Skills (with categories) → variants → versions → immutable revisions. Revisions are deduplicated by content fingerprint; different content under the same version is kept separately, with origins and import time shown in the detail view.
- If a revision is tampered with on disk, it is marked "fingerprint mismatch" and is not distributable.
- The Skills page has a compact list on the left and details on the right, with categories in the navigation. Details have four tabs: overview and distribution, variants and versions, verification and files, and history. Takeover, upstream updates, drafts, AI reviews, local edits and the trash are in the menu above the list.

### Variant isolated load verification

- `library-verify` verifies one immutable revision for a target: it first checks `SKILL.md` and the frontmatter `name` / `description`, then compares content with the previously imported revision of the same variant and flags added or changed sensitive files, executable files, and outside symbolic links (links that resolve outside the skill directory; their targets are not followed or read).
- For Codex and Claude Code, the revision is copied into a one-shot isolated HOME and the real Harness runs an offline load probe. Verification only reads the skill list or initialization event; it does not execute inline commands in `SKILL.md` or scripts bundled in the revision. On macOS, `sandbox-exec` denies networking and only allows writes inside the run directory, which is deleted afterwards. A missing executable, unavailable isolation environment, load timeout, or unrecognized output is recorded as "unverified"; an unverified result never overwrites an existing passed/failed result.
- The other installable presets show manual acceptance steps and record manual pass/fail results like custom Harnesses; after copying the skill yourself and confirming it, record the result with `--manual passed|failed [--note <note>]`. MCP only returns the pending outcome and steps for these targets, without writing a record. A manual pass cannot be recorded when the structure check failed. Codex and Claude Code remain automatic-only and do not offer manual acceptance.
- Results are stored per revision × target in `<data directory>\library\verifications.json` and shown in CLI, MCP, and desktop details. If a custom Harness is hidden, its history remains and is marked "not configured on this machine".

### Drafts and variants

- Drafts are local-only editable copies under `<data directory>\drafts\`; they belong only to this machine, are never synchronized, and are excluded from legacy backups and fingerprints.
- `draft-create --from <revision>` copies a library revision into an editable draft, while `draft-import <folder>` imports an external folder as a draft; files in the draft content path can be edited directly.
- `draft-verify <id> --target <target>` runs the same structure, content-diff, isolated-load, and manual-acceptance checks as `library-verify` for the current draft content. Records are tied to the current content fingerprint; after further edits, older records are marked as needing verification again.
- `draft-promote` can import only when the current content has passed at least one target. If every target failed, is unverified, or was verified before the content changed, promotion is refused with the reasons listed; the desktop promote button is disabled in the same situation.
- Promotion can create a general or dedicated variant: the `general` variant is target-independent and cannot carry targets; a dedicated variant uses `--variant <name>` and repeatable `--target` values for one or more Harnesses. Targets are stored as sorted, deduplicated canonical keys: preset ids for presets, and always `custom:<id>` for custom Harnesses. Adding `--target` to a variant with no targets is rejected with a message that it is treated as a general variant; remove `--target` to use that general variant, or use a new variant name with `--target` to create a dedicated variant.
- Drafts expire seven days after creation. A later draft command shows a notice during the final 24 hours, and a still-later draft command cleans expired drafts. Promoted revisions are unaffected by draft cleanup.
- `library-show` revision details show "pending supplementary verification" (`pendingTargets`) and "distributable to" (`distributableTo`). Use `library-verify` to supplement verification for other targets or on another computer; results are written to `<data directory>\library\verifications.json`, which lives inside the library; verification results for preset Harnesses travel to other devices through new-version sync, while verification for custom Harnesses stays local. A revision that failed a target is not distributable to that target.
- MCP can create, import, read, write and verify drafts, and only touches the isolated draft. `promote_draft` adds a draft to the library after a preview and confirmation (see "Confirming changes from the CLI and MCP"). Manual verification results can only be recorded by you in the CLI or desktop app.

### Variant matching and per-machine install

- Matching rules: a dedicated variant for the Harness wins first, otherwise a generic variant is used (`general` or a variant with no targets, such as one created by import `--decide …=variant`, or by choosing a new variant during migration); variants pulled from another device by new-version sync carry their synced targets, so a dedicated variant still matches by its targets on the peer. Multiple dedicated variants or multiple generic variants require an explicit `--variant <target>=<variant>` choice. A target with neither a matching dedicated nor a generic variant is skipped with a reason. Another variant can be tried through `--variant`, but it must first pass verification for that target. If a better dedicated variant appears after installation, local records and later previews only show a hint; the existing installation is not changed.
- New installs follow the recommended revision by default (`follow`); installation or update is allowed only when that revision is intact and has passed verification for the target.
- Installation writes `<Harness skills directory>/<Skill name>`; see "Distribution preview and confirmation" below for the method and confirmation flow. Symbolic links that stay inside the skill directory keep their original targets verbatim; they are not followed and their target content is not copied. A revision containing escaping symlinks is neither installed nor updated; the rule is described in the next section. An existing directory (including a copy pending takeover confirmation) that was not installed from the library by this program is never overwritten and is preserved as skipped.
- Install records live in `<data directory>\library-installs.json` with target, variant, version, revision, verified content fingerprint, method, optional `linkTarget`, path, and time. The file is machine-local: it is not synchronized and is excluded from legacy backups and fingerprints. A registered install counts as managed in `harness-scan`; a copy install no longer counts as managed after its directory is modified, while a link or junction install points into the library and always counts as managed (the library revision is read-only, so it cannot be edited inside the Harness; see the next section).

### Distribution preview and confirmation

- `library-install <Skill> --target <target>...` now always creates a distribution preview first and no longer accepts `--yes`; `library-distribute <Skill> [--target <target>]... [--remove <target>]...` uses the same structure for new installs, follow-the-recommendation updates, and removals. A preview writes neither Harness files nor install records.
- The JSON/desktop preview is grouped by Harness. Each item shows its action (install/update/remove/keep/register), cause, status and reason, source/target revisions, the added/removed/modified file diff computed from `revision.json`, the planned distribution method, the currently observed target state, and whether it is selectable and selected by default.
- Executable removals are still unchecked by default; confirm them explicitly with `--select <Skill>@<target>`. Use `--deselect` to cancel a default-selected install or update.
- When executable items from several Harnesses point at the same target directory they appear in `conflicts` and are all unchecked by default. Confirmation must choose exactly one source per directory; otherwise it exits with code 1 and writes nothing.
- There is a single rule for escaping symlinks, shared by install, update, and the content check (the "outside symlink" flag of `library-verify` and `draft-verify`): any absolute target counts as escaping (revisions are copied and synchronized to other machines, where an absolute path is meaningless), and so does a relative target that leaves the revision root when resolved segment by segment from the link's directory (following other links inside the revision). An install or update item with escaping links is blocked and cannot be selected; the reason lists the links, JSON reports them in `outsideLinks` (`path`, `target`), confirmation writes nothing for it, and other items in the same distribution proceed as usual. Links that stay inside the revision (including ones that pass through `..` but remain inside) distribute normally.
- Copies pending takeover confirmation (see "Discover and take over existing skills") are listed in the same skill's distribution preview as registration items (action `register`, id `<Skill>@<target>#<directory name>`), unchecked by default. Only after selecting one with `--select` and confirming is the copy registered as managed by this program: the original stays as it is and an install record is written, so it can later be updated, pinned or uninstalled like any other install (it follows the recommended version by default). If the record cannot be written, the copy goes back to pending. Left unchecked, the copy stays pending. If the copy changed after takeover, is a link, or has a directory name that differs from the skill name, the item is blocked, cannot be selected, and says why it was not taken over.
- Confirmation must pass the preview's `--preview-id`. The id binds the request, library revisions, and observed target-directory state. If either changes after the preview, the program recomputes the preview, refuses execution, and reports the new preview id; a forged id is refused with zero writes as well.
- Distribution prefers a symlink, tries a junction only on Windows, and falls back to a copy. Links, junctions, and copies are first created in temporary staging and verified against the revision fingerprint. The record's `method` is the actual `link`/`junction`/`copy`, `fingerprint` is the content fingerprint verified at install time, and `linkTarget` stores the exact target string used to create the link or junction. A link or junction install points at the library revision itself, and revisions are read-only: editing those files inside the Harness fails. Create a draft or import a new revision instead (see the local-edit protection section).
- MCP is read-only: `list_library_installs` queries local install records, `preview_distribution` returns exactly the same preview as CLI `library-distribute --json`, and `match_library_variants` remains a read-only install/update preview entry point. The CLI preview additionally carries `status` and confirmation details. Run the change with `distribute_library_skill`; see "Confirming changes from the CLI and MCP".

### Harness category links

- `harness-category-link <target> <category>...` / `harness-category-unlink <target> <category>...` maintain persistent links between a Harness and categories on this machine; `harness-category-links [--target <target>]` lists them. Links are local-only — they are stored in `data/harness-tags.json`, are never synchronized, and never modify any Harness directly.
- `library-link-distribute [--target <target>]...` produces a read-only link distribution preview: a skill matching linked categories yields exactly one suggestion per target even when several categories match (`linkedBy` lists every matching category); skills that were never categorized or whose categories were cleared never trigger linked installs.
- An uninstall suggestion appears only for an install that was made through linked distribution, has since lost every link, and is not manually kept — and it is unchecked by default. Skills installed manually (`library-distribute` / `library-install`) are unaffected by link changes. Skills deleted from the library (via `library-delete` or a synced deletion record) produce uninstall suggestions on every target where they are installed (linked, manually kept, and manually installed alike), unchecked by default, and Harness installs stay untouched until confirmed.
- `library-install-keep <Skill> --target <target>` manually keeps an install so link changes no longer affect it (the preview shows it as a non-selectable "manually kept" item); `library-install-unkeep` removes the keep and restores link semantics.
- As with unified distribution, every change only happens through a `library-link-distribute` preview confirmed with its `--preview-id`; stale or forged preview ids are refused with zero writes, and linking, keeping, and category changes themselves never touch Harness directories or install records.
- Renaming a category rewrites the links to follow the new name; when a category rename arrives from another device through sync, local links follow the new name too. Deleting a linked category lists the linked Harnesses in the confirmation prompt, and afterwards the link is kept but shown as missing and matches nothing.
- MCP is read-only: `list_harness_links` and `preview_link_distribution` return exactly the same result as the corresponding CLI `--json` output and never execute or write.

### Pinning versions, updates, and rollback

- A local install record's `mode` is either `follow` (follow the recommendation) or `pinned`. It is stored only in `<data directory>\library-installs.json`; this is machine-local state and is not transferred to other devices by new-version sync.
- `library-installs` emits a top-level `updateSuggestions` array only for following installs when the recommended revision changes. Pinned installs never appear in it. A blocked suggestion carries `status: "blocked"` and `reason` (for example, the revision has not passed verification for that target); an updatable one carries `status: "ready"`. When the recommended revision has a sync conflict, update suggestions for that variant are paused until the conflict is resolved.
- `library-update [--skill <Skill>]... [--target <target>]...` batch-updates all following installs and spans Skills by default; both filters are repeatable. Pinned installs are not updated: they are listed as "keep" in the preview with the reason that batch update skipped them because they are pinned.
- `library-pin <Skill> --target <target>...` pins an install. Without a version it only changes the install record at the current revision; with `--version <version>` or `--revision <revision>` it first switches the content and then pins it. The target revision must be intact and verified for that target. If one version has multiple revisions, `--revision` is required to choose one.
- `library-rollback <Skill> --target <target>... (--version <version> | --revision <revision>)` can only return to a revision whose version is not newer than the current one (another revision of the same version is allowed; targeting the current revision reports that no rollback is needed); a successful rollback automatically pins the install. This is rollback of a local installed version and is unrelated to migration rollback.
- `library-unpin <Skill> --target <target>...` removes the pin and restores following. It only changes the install record and does not change Harness content. Afterwards the install appears again in `updateSuggestions` and batch-update previews.
- All four version operations create a preview first and execute only with `--preview-id`; preview ids start with `vp-` and bind the request, library, and observed target state. A stale id must be previewed again. `--select` / `--deselect` can still adjust the default selection during confirmation.
- If an update, pin-to-revision, or rollback fails (including failure to write install records), the program restores the pre-operation content as far as possible: link installs get their original link back and copy installs get their original directory back. The command still exits with code 0 and reports the failure and recovery per item.
- Known consequences remain unchanged: files of a link/junction install cannot be edited inside the Harness because the library revision is read-only, and links into the new-version library become dangling after migration rollback.

### Local edits and directory-conflict protection

- Detection: `locally modified` means a copied install no longer matches its install-record fingerprint, or a link/junction install node was replaced by a directory or repointed; `library content modified directly` means revision content no longer matches the revision manifest fingerprint; `locally managed` means the user chose to keep local content and future distribution must not overwrite it; `install directory missing` means the install record remains but the directory is gone. Detection and pausing are scoped to the affected item only — other skills, Harnesses, and unaffected revisions continue to preview and distribute normally.
- `library-local-edits [--skill <name>] [--json]` read-only lists these live states, file-level diffs, saved drafts, directly modified library revisions, and backups. For a locally modified install with a record, the choices are: keep (`library-local-keep <Skill> --target <target>`, turning it locally managed); save back (`library-local-save <Skill> --target <target>`, copying it into a draft that still needs `draft-verify` / `draft-promote`); or replace (`library-distribute <Skill> --replace <target>`).
- The replace preview shows the diff from local content to the target library revision. Before an actual replace, the current local content is always backed up under `<data directory>\local-edits\backups\`; if backup fails nothing is written. When both the replace item and the local content are selectable they form a same-path conflict, and confirmation must choose exactly one of `<Skill>@<target>` (replace with library content) or `<Skill>@<target>#local` (keep local content). When a replace is confirmed together with other items and the final install-record write fails, the replaced content is restored and the locally managed mark stays as it was; the pre-replace backup is kept, and the result's `reason` and `backup.path` show where it is. The same applies when placing the new content fails after the backup: local content stays as it was and the `reason` gives the backup location and id.
- When a foreign directory occupies the target path without an install record, ordinary distribution keeps the existing "already exists" skip behaviour; only an explicit `--replace` offers the "replace / keep local content" choice. Choosing keep registers the directory as locally managed so it is never removed or overwritten; a later `--replace` can still restore library tracking.
- Library revisions become read-only once written, whether they come from migration, adding, importing, draft promotion, upstream updates, sync, or restore. Revisions left by older versions are protected on the next start; only permissions change, never content. Link and junction installs point at the revision itself, so changing, adding, deleting, or renaming files through them fails. To make changes, create a draft with `draft-create --from <revision>` or import a new revision. Drafts, copy installs, locally managed content, and backups stay writable. Trash purge, migration rollback, and `isolation-clean` handle the permissions themselves; when a purge fails (for example because a file is in use), the original content is unchanged.
- What the protection covers: Windows uses the read-only attribute plus one permission entry denying everyone write and delete access; macOS/Linux removes the write permission bits. It prevents accidental edits, not an administrator, root, or a program that deliberately changes permissions. On disks without permissions, such as exFAT/FAT, it is only partly effective. Files that have other hard links are left alone so that the same file outside the revision is not affected. When protection is incomplete, `library-show` reports `writeProtected: false` (the desktop shows a warning badge) and content checks still apply. If a Harness needs to write into its own Skill directory, use a copy install.
- To delete the whole data directory by hand, lift the protection first. Windows: run `icacls "<data directory>\library" /remove:d *S-1-1-0 /T /L /Q`, then `attrib -R "<data directory>\library\*" /S /D`. macOS/Linux: run `chmod -R u+w "<data directory>/library"`.
- A revision that was still changed (left by an older version, or by bypassing the protection) is detected as `library content modified directly`. New-version sync skips that revision, neither overwriting the remote object nor the local content. `library-revision-import <revision>` imports the current content as a draft pending verification. When an intact copy install or the new-version-sync remote object is available, `library-revision-restore <revision>` previews and confirms restoration; the modified content is backed up first. Without a reliable source, import is the only option.
- The library list, local edits, sync status, registration preview, and category-link preview judge whether content changed by file size and modification time, reusing the previous check in memory only when nothing changed. Upload, distribution, and registration always re-check all content before executing, so a change that preserves size and modification time may temporarily look intact in the interface, but is never uploaded, distributed, or registered because of that.
- Pausing also covers version updates and uninstall suggestions after deletion: following installs that are locally modified, locally managed, modified directly in the library, or missing appear as `blocked` in `library-installs` `updateSuggestions` and in the `library-update` preview, with the same `reason` as the distribution preview; neither importing an upstream update nor advancing the recommendation changes them, while other installs update normally. `library-pin` and `library-rollback` also block locally modified installs, and the `reason` lists keep, save back, or replace. Uninstall suggestions for a deleted Skill never remove locally modified or locally managed content either; for a locally modified item they only offer keep (`library-local-keep`), save back as a draft (`library-local-save`), or deleting the directory yourself in the Harness, and no longer suggest replace; for a locally managed item they only offer save back as a draft (when an install record exists) or deleting it yourself. `library-local-edits` shows the same reasons and options for these items of a deleted Skill.
- MCP is read-only: `list_local_edits` returns the same result as CLI `library-local-edits --json`; it exposes no keep, save, replace, import, or restore tools. Those changes still require CLI or desktop confirmation.

### Upstream update checks and batch updates

- `library-upstream-check` and the desktop library list's "Upstream updates" area access sources only when you explicitly run the command or click "Check upstream updates". The check shallow-clones each Git source once per distinct source and then reads the recorded repository-relative path.
- Each item has one of four statuses: "update available" means upstream content differs from the current recommended revision; "up to date" means they match; "locally modified" means the recommended revision did not come from that source and was imported later, or its content no longer matches its fingerprint (for example after direct edits through a link install in a Harness); "failed" means the source could not be pulled, the recorded path no longer exists, or it has no skill manifest. One failed item does not block other sources.
- Checking is read-only. Confirmation requires the preview id beginning with `up-`; updatable items are selected by default, except items whose upstream version is lower than the current recommendation, which are unselected by default with the reason stated (use `--select` to adopt them); `--select` / `--deselect` can adjust the set, and a stale id requires a fresh check.
- Confirmation imports not-yet-imported upstream content as a new version of the same variant. The version comes from `SKILL.md` frontmatter and defaults to `1.0.0`; content already in the library and verified only has its recommendation advanced.
- A newly imported revision advances the recommendation only after it passes verification for at least one target and a later check is confirmed. Until it passes, or if verification fails, the recommendation and installed versions remain unchanged.
- After the recommendation advances, following installs appear in `library-installs` `updateSuggestions`, while pinned installs do not; use `library-update` to preview and update those installs. Locally modified or locally managed installs only get a `blocked` suggestion stating why they are paused, and are never overwritten.

### Recommended versions and history

- The first imported version of each variant automatically becomes the recommended version (during migration all revisions share one timestamp, so the highest version wins); afterwards importing older versions, new revisions of the same version, or even higher versions never advances the recommendation — advancement only happens through manual reselection, or through confirmation in the upstream update check after verification passes (see "Upstream update checks and batch updates").
- `library-recommend <name> [--variant <variant>] (--version <version> | --revision <revision>)` manually reselects the recommendation; reselection only writes the library index and never touches any Harness, state.json, or the hub, and missing or ambiguous targets are refused with zero writes.
- `library-history <name> [--variant <variant>]` lists version history in reverse import order (newest first) with version, revision, origins, integrity, and verification status; verification status comes from the variant isolated load verification records and is listed per target (target name and passed / failed / unverified): the revision is "verified" when any target passed while the revision is intact, otherwise "failed" when any target failed, and "unverified" when there are no records.
- The desktop library detail shows each variant's recommended version and history list, and non-recommended revisions offer a one-click "Set as recommended"; MCP only exposes queries (`get_library_skill` includes the recommendation, `get_library_skill_history`), not reselection.

### Unified skill import

- The desktop library view's "Import skills" area and the CLI `library-scan` / `library-import` commands share one entry point for folders, ZIP files, and Git URLs (`file://`, `https://`, `http://`, `ssh://`, `git://`, and scp-style `user@host:path`). Git subdirectory links support `/tree/<ref>/<subdir>`, `/blob/<ref>/<subdir>/SKILL.md`, GitLab `/-/tree/…`, and Gitea/Forgejo `/src/branch/…`.
- Import always scans first and then imports only the selected entries; scan results are all unselected by default. A directory is recognized as a skill when it contains `SKILL.md`, `skill.json`, `skill.yaml`, or `skill.yml`; scanning descends at most 4 levels, skips dot-directories, `node_modules`, `target`, and `dist`, never follows symlinks, and does not descend below a recognized skill.
- Scan results list dependency directories with at least 200 files in `dependencies` (`node_modules`, `bower_components`, `.venv`, `venv`). This is only a hint: selected content is still imported whole and the program never trims it; remove such a directory from the source and scan again if you do not want it. The desktop app does not preselect these skills.
- The original folder, ZIP, and repository remain byte-identical. Each selected entry becomes a new Skill (one general variant, one version, one revision, with the first version recommended automatically) and records its origin: the folder path, the ZIP and entry path, or the Git URL, repository-relative path, ref, and commit.
- A scanned skill whose name already exists in the library is never merged automatically: without confirmation it stays pending and is not imported; use `library-compare` to inspect the difference, then confirm the merge mode with `--decide`. Unknown selected paths or normalized name collisions among selected non-same-name entries still reject the whole import with zero writes.
- A ZIP is checked completely before any file is written; if it contains path traversal or absolute-path entries, the whole ZIP is refused without writing files. Git clone failures, missing repository subdirectories, or sources with no skills leave the library unchanged and explain why.
- Import writes only the new library and never modifies any Harness, `state.json`, or the legacy hub. In isolated mode, local folder, ZIP, and `file://` Git sources must be inside the isolation root.
- MCP offers the read-only `scan_library_import` and `compare_library_import`, plus `import_library_skills` for importing after confirmation. `library-add` remains the low-level command for adding one folder to the library (optionally with `--skill` to place it under an existing Skill).

### Same-name skill comparison and merge

- `library-compare <source> [--select <path>]... [--json]` is read-only: for every existing variant it compares the candidate with the latest revision by import time, showing file-level additions, removals, modifications, line diffs, the candidate location, and the existing revision origins.
- `library-import … --decide <path>=<history|variant|separate>[:<name>]` confirms each same-name item: `history` adds it to an existing variant (the optional name is the variant name, default `general`), `variant` creates a new variant, and `separate` creates an independent Skill. Without an explicit name the candidate directory name is used, with `-2`, `-3`, and so on appended after normalized-name collisions.
- If the candidate fingerprint matches an existing revision exactly, the import result is duplicate: only the origin is appended, no new revision is created, and no `--decide` is needed.
- In a batch import, undecided same-name items enter pending, are not imported, and make the CLI exit 1, while confirmed or non-same-name items still import; invalid `--decide` arguments reject the whole batch before anything is written.
- `history` never advances the recommendation; only the first version of a new variant or new independent Skill becomes recommended automatically. MCP compares with the read-only `compare_library_import` tool (same JSON as the CLI) and imports with `import_library_skills`; same-name items without a chosen resolution are returned as pending and nothing is written.

### Discover and take over existing skills

- The desktop library view's "Discover existing skills" area and the CLI `harness-scan` / `harness-takeover` commands scan harnesses for skills that are not managed yet: the scan covers the skill directories of detected presets and saved/custom harnesses; the shared directory `~/.agents/skills` is included, while the Skills hub next to the program (`skills/`), `.system`, app built-ins, and Orca Bot directories are never scanned. Links pointing elsewhere are marked `externalLink` and shown read-only.
- A copy counts as managed and is no longer listed when it links into the hub or the library, when a legacy distribution record still matches its content unchanged, or when it was registered after distribution-preview confirmation. Identical content is merged into one row by revision fingerprint, showing every harness it appears in and each copy location (including link markers).
- Takeover goes through the unified import pipeline, and same-name skills still require `library-compare` plus a `--decide` confirmation — nothing is merged automatically. Harness originals are never deleted, moved, or rewritten; symlinks pointing outside the library are only read, never written through. Taken-over copies stay "pending confirmation" until the distribution preview confirms them; only then are they registered as managed by this program (select the matching registration item in the distribution preview and confirm).
- Takeover scan uses `dependencies` in the same way to hint at large dependency directories; takeover imports the whole content and leaves the originals untouched.
- MCP exposes only the read-only `scan_harness_skills` tool (same JSON as CLI `harness-scan --json`); no takeover tool is exposed.

### Clean up stale legacy install records

- Install records in the legacy `state.json` whose target no longer exists are labelled **记录已失效** (stale) and are never used to redistribute. A record is not stale when its drive is disconnected or unreadable.
- The Harness page shows how many there are and cleans them after you review the list. On the command line, `stale-records-clean [--json]` lists them and `--preview-id <id> --all` cleans them all; use `--select` to pick individual ones.
- Nothing is removed automatically. `state.json` is first backed up to `<data directory>\backups\stale-records\`; if the backup fails, nothing is cleaned. Only records are removed, never skill directories.

### Categories and locking

- A Skill can belong to multiple categories at once. A fresh library ships with 5 preset categories: 开发, 文档, 数据, 设计, 效率; presets can be added to, renamed, and deleted just like custom categories. Deleting a category only removes the association — the Skills themselves are never deleted.
- Setting categories manually (CLI `library-category-set` or the desktop detail pane's "Edit categories → Save and lock") locks them: locked categories are never overwritten by auto-classification; `library-category-unlock` or the desktop "Unlock" button lifts the lock while keeping the categories. Clearing categories (`--none`, or saving with nothing checked) returns the Skill to "uncategorized" and unlocks it. During migration, legacy skill tags map to locked categories.
- `library-categories` lists the effective categories with per-category Skill counts; `library-list --category <name>` and `library-list --uncategorized` filter the list by category or uncategorized (mutually exclusive); the desktop Skills page offers the same filtering through the left category column, plus add, rename, and delete operations.
- Adding requires a non-duplicate name; renaming updates every Skill entry without changing lock state, and is refused when the target collides with another category (case-only renames are allowed). `library-category-set` only accepts existing categories — unknown ones are refused with the available categories listed.
- `library-category-delete <name>` first shows the impact when the category is still used by Skills or linked to Harnesses (which Skills use it and their lock state, which Skills would become uncategorized, linked Harnesses); without `--yes` the exit code is still 0 and nothing is written — pass `--yes` to confirm.
- MCP is read-only: `list_library_categories` queries the category listing, `list_library_skills` supports the `category` / `uncategorized` filter parameters (mutually exclusive). `propose_skill_categories` only adds a suggestion to the AI review queue; it cannot change categories directly, create one, or touch a locked skill.

### AI auto-classification

- `library-ai-config --endpoint <http(s) URL> --model <model> --api-key-env <env var>` configures an OpenAI-compatible endpoint. The key is read only from the named environment variable into the local secret store; it is never written to `library-ai.json`, echoed back, or synchronized. `--clear-api-key` removes only the key, while `--clear` clears both config and key. Without configuration, ingestion and manual classification send no requests and do not create `library-ai.json`.
- Once configured, `library-add`, `library-import`, and draft promotion (`draft-promote`) automatically classify newly ingested revisions; `library-ai-classify [Skill...]` runs classification manually. The first request contains only the Skill name and description; a second request with a sanitized SKILL.md body is made only when confidence is low. Attachments, references, and script contents are never sent.
- Sanitization removes code blocks and masks email addresses, local paths, URL credentials, common token/key shapes, and assignments such as `api_key`; requests and error summaries never contain the API key.
- High-confidence results using existing categories are applied directly (without locking). Proposed new categories, low confidence, or call failures go to `library-ai-review`. `library-ai-approve <Skill>` applies the review suggestion and locks the categories, while `library-ai-dismiss <Skill>` dismisses it; failed items can only be retried or dismissed. Locked Skills, including locks arriving through sync, send no requests.
- Transport errors, HTTP 408, 429, and 5xx are retried up to 3 attempts with 500 ms and 1000 ms backoff; other 4xx responses and malformed successful responses are not retried. The desktop Settings page edits the same configuration, and the Skills page's "AI review" panel can approve, dismiss, or reclassify.
- The endpoint, model, and review list are stored only in the local `<data dir>/library-ai.json`; they are never synchronized by new-version sync (including history and usage records) and are excluded from the legacy data backup. Categories applied directly by AI or approved from review are recorded in state history like manual changes and can be restored with `library-state-restore`. Skills in the recycle bin are never classified; restoring one brings back its categories and lock as they were and sends no request, after which the rules above apply (locked Skills send no requests, and unresolved review items reappear).

### New-version sync (S3)

- New-version sync can reuse the same bucket but reads and writes only the separate `skills-manager-v2/` prefix; legacy sync objects such as `blobs/`, `devices/`, and `_format.json` are left untouched.
- Creating the sync directory for the first time (writing `skills-manager-v2/format.json`, encrypted or not) requires storage that supports "write only if the object does not exist" (S3 `If-None-Match: *`). The program first verifies this with one-off empty objects under `skills-manager-v2/.probe/`; if the storage ignores or rejects the condition, it creates nothing, uploads nothing, never falls back to unencrypted, and explains why in the error and in `lastError` of `library-sync-status`. Otherwise, when two devices enable sync for the first time simultaneously, a late write could replace the encryption salt already in use and make uploaded content undecryptable. Sync directories that already exist do not need this capability and keep working.
- Sync covers skill revision contents plus each revision's skill / variant / version placement. Origin metadata is sanitized before storage and does not contain local paths. Since #27, sync also carries dedicated-variant targets, recommended versions and reselection records (`mode`, `setAt`), the category list (including preset renames/deletions) with lock state, verification results for preset Harnesses (`passed` / `failed`, keyed by revision × target), and shareable MCP servers. MCP secret values and local paths travel only as `<secret:…>` / `<local:…>` placeholders; after filling the local values with `library-mcp-fill`, the receiving device marks the server as writable. Metadata lives under `skills-manager-v2/meta/<device>.json|.bin` and is encrypted too when client-side encryption is enabled. A recommendation whose target revision is not ready locally is deferred instead of pointing at a missing revision; an MCP server containing a suspected secret is held back before upload and listed in `mcpBlocked` (`status=needsReview`). Every metadata item carries a version vector. When two devices change the same item, both values are kept and only that item pauses on every device — including the one that synced first — while everything else keeps syncing. The item is listed in `library-sync-conflicts` / `library-sync-conflict <id>`, the read-only MCP tools `list_library_sync_conflicts` and `get_library_sync_conflict`, and the desktop workbench; resolving it with `library-sync-resolve <id> --local | --remote [<device>]` converges every end. With three or more devices, every concurrent value is listed.
- Environment files, private keys, suspected secret values, and local user paths are kept out of synced content; verification results for custom Harnesses, local paths inside verification notes, drafts, distribution relationships, local install records and pin state (`library-installs.json`), Harness settings, `harness-tags.json`, `library-mcp-local.json`, local edit state and backups (`local-edits/`), MCP distribution write records (`library-mcp-installs.json`), and encrypted backups of tool configuration (`mcp-config-backups/`) are not synced either; verification run directories, takeover registrations (both pending and confirmed), and sync's own config, lock, and pending-upload queue stay on this machine.
- Downloads never auto-merge same-name Skills: when the local library already has a same-name Skill that shares no revision with a remote device's same-name entries, that device's revisions are skipped and listed under `skipped` with a reason that mentions the same name (同名), leaving the local Skill unchanged; later revisions of the same Skill from other devices (sharing a revision with the local one) are merged as usual. Skipped items are listed as pending same-name conflicts in `library-sync-status` and the MCP `get_library_sync_status` (`sameNameConflicts`: remote Skill name, local Skill name, source device, affected revisions, detection time); the list is refreshed after every successful sync and kept as-is when a sync fails. Same-name conflicts are resolved with `library-sync-resolve <id> --decide history[:variant]|variant[:name]|separate[:name]` (the same choice words as `library-import --decide`); the decision travels with sync to every end, the owner side renames or merges, and both ends converge — note that your local Skill or variant may be renamed by a decision made elsewhere.
- Deletions: `library-delete <Skill>` removes the Skill from the library only — revision content stays on disk and nothing in any Harness is touched; the deletion enters the recycle bin (see "Recycle bin, history, and version protection"). `remove-library-mcp <server>` deletes the server file only; Harness configs and filled local values stay. Deletions sync as deletion records (tombstones), and stale data on other devices is never re-imported. If one side deleted while the other modified, both are kept and the conflict is resolved with `--keep | --delete`. Deletion records appear in `library-sync-status` under `libraryDeletions`; for a deleted Skill, `library-distribute <Skill>` (covering every installed target when no target is given) and `library-link-distribute` offer uninstall suggestions that are unchecked by default.
- `envFile` and `privateKey` matches are hard exclusions. Revisions with suspected tokens, keys, or local paths are first held as "pending review"; the user can inspect masked excerpts and then choose "exclude" or "confirm not sensitive". Hard-excluded revisions cannot be confirmed as non-sensitive. An MCP server flagged for a suspected secret can be confirmed with `library-sync-decide --mcp <server> --not-sensitive`; the confirmation is bound to the current configuration, so changing the config requires confirming again. Private-key blocks are a hard rule and cannot be confirmed.
- Optional client-side encryption derives a key with Argon2id and encrypts content with ChaCha20-Poly1305. Every device must use the same password, and the password cannot be recovered. A wrong password refuses the sync with `口令不一致` (`password mismatch`) and writes neither to the remote nor to the local library.
- The access key, secret access key, and encryption password live only in the secret store: the OS keychain in normal mode and `<isolation root>/secrets` in isolation mode. They never appear in state files, remote objects, stdout/stderr, or values returned to the frontend.
- `library-sync-test` reports three checks separately — address, credentials, and bucket — so connection failures, bad keys, missing buckets, access denial, and missing write permission are distinguishable.
- Automatic sync runs once at startup, once per library change within a 5-second coalescing window (change detection covers the library index, verification results, MCP servers, deletion records, and sync decisions), and on a schedule (default 15 minutes; adjust or disable with `library-sync-config --interval <1..1440|off>`); a manual `library-sync` is always available. The desktop app runs the same runtime on a background thread in normal mode, and the CLI `library-sync-watch [--json]` provides it as a long-running foreground process (`--json` prints one event JSON per line); the stdio MCP server never auto-syncs and only exposes read-only status.
- Offline local changes enter a persistent queue `<data dir>/library-sync-queue.json` (enqueue time and attempt counts survive restarts); once connectivity returns they are uploaded automatically, with retries backing off from 30 seconds, doubling up to a 15-minute cap, and failed items stay queued until they succeed.
- Only one sync runs at a time, including across processes: the `library-sync.lock` file in the data directory serializes them, and a manual sync waits for an in-progress automatic sync. While a sync waits on the network you can still save categories and add Skills; it re-reads the latest local content before merging and writing, and an item changed on both sides becomes a sync conflict.
- `library-sync-status --json` and the MCP `get_library_sync_status` report `pendingUploadCount`, `pendingUploads` (queued revisions, attempts, last error), and `intervalMinutes`; **设置 → 同步** (Settings → Sync) in the desktop app configures the interval and shows the pending count, and the workbench sync status says how many items are waiting to upload.

### Recycle bin, history, and version protection

- Deletion granularity: `library-delete <Skill>` deletes a whole Skill; `library-delete <Skill> --variant <variant>` deletes one variant; `library-delete <Skill> --variant <variant> --version <version>` deletes one version; `remove-library-mcp <server>` deletes an MCP server. Deletion touches only the library and never any Harness install. Refusals: the version holding the recommended revision cannot be deleted, a variant's last remaining version cannot be deleted (delete the variant instead), and the last remaining variant cannot be deleted (delete the whole Skill instead); a version in the recycle bin cannot be recommended until restored.
- Recycle bin: deleted variants, versions, and MCP servers are recorded in `<data dir>/library/trash.json`, whole Skills keep using the deletion records in `<data dir>/library/deletions.json`; items are kept for 30 days. `library-trash [--json]` lists each item's kind, deletion time, expiry, source (local/synced), and protected revisions; `library-trash-restore <id>` restores (the explicit id is the confirmation): versions and variants return to the index, Skills and MCP servers are fully restored. Restoration is possible within 30 days and impossible after purging. Tombstones travel with new-version sync so stale data never reflows.
- History: every change to a Skill's categories, targets, or recommendation — and every MCP server addition, edit, or removal — appends one snapshot to `<data dir>/library/history.json`, kept for 30 days. History travels with new-version sync: each device publishes only its own local changes, and the view takes the union of all devices' entries (labeled with the source device and local/remote origin); entries produced by sync application itself are not shown. Restoring a state produced on another device is supported — the restore counts as a local change and syncs back. `library-state-history --skill <Skill>` / `--mcp <server>` lists newest first; `library-state-restore <entry id>` restores any earlier state. Entries referencing deleted content are refused.
- Purge: `library-purge [--json]` previews the expiry purge (each item's `keep`/`purge` action with its reason, the number of expired history entries, and whether usage records are readable); `library-purge --preview-id <id>` confirms. Confirmation re-reads usage records and recomputes the plan, refusing a stale preview id; expired history entries (including synced ones) are removed and cannot reflow on later syncs; revision directories no longer referenced locally are deleted, and when sync is configured, bucket revision objects not referenced by any device manifest are deleted too.
- Version protection: purging never touches protected revisions. Protection reasons include local installs (distinguishing "linked install points at this revision" from "copied install in use") and other devices' usage (anonymous device id prefix). Both `library-pin` pinned and follow installs count.
- Anonymous devices: `library-devices [--json]` lists syncing devices with only anonymous device ids and "Device <first 8 chars>" labels — device names, paths, Harness names, and install methods never enter usage records; `library-device-retire <device id or unique prefix>` retires a device (never the local one), after which its usage records no longer protect revisions.
- Unreadable usage records block purging: when any device's usage record or the local install record is corrupted, the preview shows `usage.readable=false` and confirmation is always refused with zero writes.
- Restoration never touches Harnesses directly: history and recycle-bin restorations list affected local installs in `harnessImpact`; Harness content changes only after a later distribution/update preview is confirmed. Installs that are locally modified or self-managed also carry `localEdit` and `reason`, and their next step points to `library-local-edits` instead of a distribution or update. Deleting or restoring an MCP server lists the Harnesses and config paths this app wrote it to; the next step is `library-mcp-distribute --remove` (after deletion) or `--target` (after restoration), and the configs themselves stay unchanged.

### MCP library

- The MCP library stores shareable MCP server definitions (one file per server under `<data directory>\library\mcp\servers\`). It requires the new library to be initialized through the migration preview and `migration-confirm` first; before that, `scan-mcp`, `import-mcp`, `add-library-mcp`, `list-library-mcp`, `library-mcp-fill` and the MCP tool `list_library_mcp_servers` all refuse and write nothing.
- Manual JSON entry: `stdio`, `http` and `sse` transports are supported; the JSON can be an object with `mcpServers`, or a single server object with a `name` field. Syntax and semantic errors point to the exact location (line/column or a `mcpServers.<name>.<field>` path), and any invalid server rejects the whole command with zero writes.
- Scan and import: `scan-mcp` read-only lists MCP server candidates configured in each Harness; entries with the same name and identical configuration (compared with real secret values, which never appear in any output) merge into one candidate recording all sources, while same-name different configurations are distinguished as `<name>@<harnessId>`. See **MCP configuration files** for the harnesses it can scan; servers defined per project in Claude Code are included too. `disabled` on a source means the server is turned off in that tool and will be imported as enabled; `dropped` lists fields that are not kept (such as `cwd` and `timeout`); unsupported servers such as WebSocket are only reported, never imported as another type. `import-mcp --select <candidate>[=<new name>]` imports only the selected entries; if a target name conflicts with an existing library entry (same name, different configuration) the whole command is rejected with zero writes, and identical entries are reported as unchanged without rewriting.
- Secret and path redaction: library files only carry placeholders `<secret:…>` (e.g. `<secret:env.GITHUB_TOKEN>`) for secret values, with real values kept only in the local secret store; local paths only carry `<local:…>` placeholders, with real values stored separately in `<data directory>\library-mcp-local.json` (outside the library directory, never part of shareable content). Environment variables that cannot be classified are treated as secrets by default.
- External agents can call both the CLI and the MCP server, so both mask MCP definitions by default. Only launch arguments known to be safe are shown (option names, package names in fixed positions, ports, and so on). Everything else becomes `<hidden:field>`, and errors never echo configuration content. This applies to text, JSON, previews, and change requests, and there is no switch to turn it off. The full launch command, before and after, is shown only under pending approvals in the desktop app. Masking affects display only: the arguments written to a harness are exact, and placeholders cannot be written back to the library or a harness.
- Each `list-library-mcp --json` entry also reports `missingSecrets`, `missingLocalPaths`, and `writable`; `writable=true` only when both missing lists are empty.
- `library-mcp-fill <server> [--secret <field>=<environment variable>]... [--local <field>=<value>]...` fills only local secrets and local paths: secret values are read only from the named environment variables (missing or empty variables are errors), while local paths are given directly. Any unknown field or empty value rejects the whole command with zero writes. Real secret values never appear in output, the library, or synced content.
- Scanning and importing never modify any Harness configuration file (including failed imports); the desktop MCP page shows the same list, and its **添加** (Add) menu imports from harnesses on this computer or accepts pasted JSON.

#### Writing to harnesses (MCP distribution)

- `library-mcp-distribute --target <server>=<target> ... [--remove <server>=<target> ...] [--preview-id <id> [--select <item>]... [--deselect <item>]...] [--json]`: first a read-only preview (no Harness configuration is written), then confirm execution with the same arguments plus `--preview-id`. A target is a write target from **MCP configuration files** (for example `codex` or `qoder.cli`), or `custom:<id>` for a custom Harness; each server picks its own write or remove targets, and remove items are unchecked by default so they need an explicit `--select`.
- Format: each tool gets its own format. Codex uses `[mcp_servers.<name>]`; OpenCode and MiMo Code use `mcp` (an OpenCode file that already has `mcp.servers` keeps the 2.x structure); all others use `mcpServers`, with different keys for the address and transport. Servers a tool cannot connect to are blocked: Codex, Antigravity, Kiro, and OpenCode 2.x do not support SSE, and Qoder IDE does not document headers. A custom Harness uses its chosen format at its MCP path.
- Environment variable references: `${NAME}` in the library becomes the notation the tool expands. Claude Code, Qoder CLI, and Kiro use `${NAME}`; Cursor uses `${env:NAME}`; OpenCode and MiMo Code use `{env:NAME}`; Codex uses `bearer_token_env_var`, `env_http_headers`, and `env_vars`. Trae, Antigravity, Alma, and Qoder IDE do not expand references, and Devin expands them only in headers. In those cases the preview says the secret will be written in plain text and leaves the item unticked; the real value is written only after you tick it. If the variable is not set on this computer, the item is blocked. Secret values never appear in previews, errors, logs, or write records.
- Only its own content: write records live in `<data directory>\library-mcp-installs.json` (local only, never synced, no real secret values). Only entries this program wrote, and that have not been changed since, are updated or removed. An update changes the launch command, arguments, address, environment variables, and headers; the disabled state, timeouts, and other fields you set in the tool, along with comments, ordering, indentation, and line endings, stay exactly as they are. Servers defined per project in Claude Code are read but never written.
- Backup and restore: the original file is encrypted and backed up on this computer before each change. The 10 newest backups of each file are kept, with the key in the system keychain. `library-mcp-backups [--json]` lists them and `library-mcp-restore <backup id> [--json]` restores the whole file, which also undoes later changes and needs your approval in the desktop app. The content before a restore is backed up too. If the backup fails, nothing is written.
- Writing files: a temporary file replaces the original, and a failure restores it. Symbolic links stay links. Claude Code's configuration is written under its own lock. No configuration file is created for a tool that does not appear to be installed. Entries that older versions wrote to `~/.opencode.json`, which OpenCode does not read, move to the file OpenCode reads on the next update.
- Preview ids are tied only to the MCP servers in that file. Changes a tool makes elsewhere in the file do not affect confirmation; a change to the MCP servers invalidates the id and needs a new preview. Entries missing local secrets or paths are "pending fill": fill them with `library-mcp-fill` first. One paused or failed item never affects the others.
- The preview says when other tools are affected: Devin and MiMo Code also read Claude Code's configuration, and Devin reads Cursor's and OpenCode's.
- After a written server is re-filled locally with `library-mcp-fill`, the preview shows it needs rewriting (`action` is `update` and `cause` starts with "重写：" (rewrite)) instead of "up to date": every fill records the server's fill time `filledAt` in `library-mcp-local.json` (never the secret value or any hash of it), and a fill time later than the last write means the entry needs rewriting; confirming writes the new values.
- The MCP tool `preview_mcp_distribution` offers the same read-only preview ; `distribute_library_mcp` can only submit a request that you approve in the desktop app. The desktop MCP page offers the same per-server target selection, preview and confirmation. Clearing a tick removes the server from that harness, and the removal must be ticked once more before it runs.

### Confirming changes from the CLI and MCP

The desktop app, CLI and MCP share the same checks, so the same invalid input is refused for the same reason. A write from the CLI or MCP takes two steps:

1. The first call only returns a preview and changes nothing. An ordinary change also comes with a one-time confirmation code (`status` is `needsConfirmation`, the code is in `confirmation.code`).
2. Repeat the call from the same entry point with the same arguments and the code: append `--confirm-code <code>` in the CLI, or pass `confirm_code` in MCP.

```powershell
.\SkillsManager.exe library-distribute pdf-tools --target cursor
.\SkillsManager.exe library-distribute pdf-tools --target cursor --confirm-code ABCD-EFGH-JKLM
```

- A code is valid for 10 minutes, works once, and only at the entry point that issued it (for MCP, also only in the same session). It becomes invalid when the arguments, content or target change, and you need a new preview. Unrelated changes, such as background sync recording its progress, do not affect it.
- The code is shown only to the caller. Only a digest is stored on disk, and it never appears in logs, synced content or migration backups. `--yes`, `-y` and `--preview-id` do not replace it.
- Changes that involve executable files, MCP launch commands or connection details, or permission declarations in `SKILL.md` never get a code. The CLI and MCP can only file a request (`pendingApproval`), and you must approve it under **待批准** (pending approval) on the desktop workbench, which shows the reasons, the list of changes and the launch command. A request whose content changed afterwards becomes invalid and is not executed.
- For CLI commands that use preview ids, the first run of such a change only shows the preview (`needsApproval`); run it again with `--preview-id` to file the request.
- The old commands `install` and `uninstall` and the old tools `install_skill` and `uninstall_skill` only translate their arguments into a library import or distribution, with the same confirmation, approval and local-edit protection. Whatever has no clear equivalent is refused with the new command to use, and nothing changes: same name with different content, a source that is not the recommended version, a multi-skill source with a target, an unknown target or the old hub, or a copy this program did not install. `--conflict` and `conflict_policy` no longer have any effect, and install or uninstall requests left over from before the upgrade can't be approved any more.
- To look up requests, use `change-requests` and `change-request <id>` in the CLI, or `list_change_requests` and `get_change_request` in MCP. Neither can approve.
- Writes that need no code: creating, importing and verifying drafts, saving a local edit or a modified revision as a draft, running a sync manually, and category suggestions (which only enter the review queue).
- When a tool, source or the library is unavailable, the operation stops with a reason and leaves no partial writes. Only one change runs at a time, including changes made in the desktop app.

### Built-in maintenance Skills

The app ships five sets of instructions for external agents. They teach an agent to do maintenance through this app's MCP tools instead of editing the library or harness folders directly:

- `skills-manager-variant`: creates a draft from a library revision, edits it, verifies it for each target, and stores it as a variant once you confirm. The original stays unchanged.
- `skills-manager-import`: scans a folder, ZIP or Git repository, compares same-name items one by one, waits for you to choose how to merge each, and imports them once you confirm.
- `skills-manager-update`: checks upstream, adds and verifies new versions, updates installs in batches, and handles pinning and rollback. Pinned and locally edited installs are skipped.
- `skills-manager-classify`: looks at uncategorized Skills and pending reviews and can only suggest categories, never change them. It then distributes by the links between harnesses and categories.
- `skills-manager-mcp`: imports, adds and changes MCP servers, handles values that still need filling in, and writes servers to harnesses or removes them. Changes to launch commands can only be requested, and secrets never pass through the agent.

Installing and upgrading:

- In the desktop app, tick harnesses under **维护 Skill** (maintenance Skills) on the Harness page, then preview and confirm. Installed versions are shown there too.
- In the CLI, `maintenance-skills [--json]` shows the status. `maintenance-skills-distribute --target <maintenance Skill>=<target> ... [--remove <maintenance Skill>=<target> ...] [--preview-id <id> [--select <item>]... [--deselect <item>]...] [--json]` installs or removes. The MCP tools are `list_maintenance_skills` and `distribute_maintenance_skills`.
- When an app update brings a newer version, the status shows that an upgrade is available. Running `maintenance-skills-distribute` without a target previews every available upgrade with both versions and the file changes, and nothing is upgraded until you confirm. An installed version newer than the bundled one is never downgraded.
- Removals are not selected by default. They delete only the copy in the chosen harness and never affect the library.
- Locally edited copies and other folders with the same name are left alone by default. If you explicitly select a replacement, the old content is backed up to `local-edits/` first. Other folders are never removed.

These are system tools: they are not in the library, do not appear in categories, the uncategorized list or the takeover scan, and are not synced. Their install records stay on this computer. Library Skills cannot use these five names.

Adding to the library and installing into a harness are previewed and confirmed separately, and changes that involve executable files still need your approval in the desktop app. If a required MCP tool is missing or fails, the agent should stop writing and explain why.

## External Agent Integration (MCP Server & CLI)

SkillsManager comes with a built-in standard stdio JSON-RPC 2.0 MCP server and Windows console CLI for AI coding agents (such as Claude Code, Claude Desktop, Cursor, Windsurf, etc.) to manage skills and MCP servers programmatically.

### 1. Connecting as an MCP Server

Add to your agent's MCP configuration file:

```json
{
  "mcpServers": {
    "skills-manager": {
      "command": "D:\\path\\to\\SkillsManager.exe",
      "args": ["mcp"]
    }
  }
}
```

*Tip: In Skills Manager desktop UI under **设置 → 高级 → 接入本机 Agent** (Settings → Advanced → Connect local agents), you can tick the agents to connect, preview the change, and write it in one step.*

**MCP Tools Exposed:**
- `list_agents`: list supported local agents and their skill directories; `include_hidden: true` also lists hidden ones.
- `list_harness_presets`: list detection, addition, and abnormal states for the 8 preset Harnesses; also accepts `include_hidden`.
- `hide_agent`, `unhide_agent`: hide or restore a Harness by `agent_id`; returns a preview and a confirmation code first. Files and configuration are kept.
- `list_skills`: list installed skills and their agent coverage.
- `inspect_source`: inspect a GitHub/Git URL or local folder for skills and MCP servers.
- `install_skill`: old tool name that now follows the library flow; returns a preview and a confirmation code first. `target_agent_ids: []` only adds the skill to the library; agent IDs distribute the same content from the library (it must already be there and verified). Omitting the field returns the source contents and available agents.
- `uninstall_skill`: old tool name that only removes copies installed by this program; returns a preview and a confirmation code first. Omitting `agent_ids` lists the install locations and deletes nothing.
- `list_mcp_servers`: list configured MCP servers across agents. Secrets are replaced with `<secret:field>` placeholders and the raw configuration is left out.
- `scan_mcp_import`: read-only scan of the harnesses for MCP servers that can be imported into the library, also without secrets; the result matches CLI `scan-mcp --json`.
- `list_library_mcp_servers`: list servers in the MCP library (same as `list-library-mcp --json`).
- The old `install_mcp_server` and `remove_mcp_server` are retired and no longer listed: calls are refused, and requests left over from before the upgrade can't be approved any more. Use `distribute_library_mcp` (CLI `library-mcp-distribute`) to write or remove library services.
- `sync_skills`: the old sync is retired; calling it only points to the new sync (`library-sync`).
- `list_library_skills`: list Skills, variants, versions, revisions, origins, and integrity in the new library; the result matches CLI `library-list --json`. Optional parameters `category` (only that category) and `uncategorized` (only uncategorized; the two are mutually exclusive).
- `list_library_categories`: list the categories of the new library with per-category Skill and locked counts; the result matches CLI `library-categories --json`.
- `get_library_skill`: show one library Skill's detail and file list using the required `name` parameter; the result matches CLI `library-show <name> --json`.
- `verify_library_revision`: verify a library revision using the required `revision` and `target` parameters; the result matches CLI `library-verify <revision> --target <target> --json`.
- `list_drafts`: read-only list of current drafts; `drafts` entries match CLI `draft-list --json`, without cleaning expired drafts or writing notice markers.
- `list_library_installs`: read-only list of local Harnesses and library install records; the result matches CLI `library-installs --json`.
- `match_library_variants`: read-only variant-match install/update distribution preview; the result matches CLI `library-install ... --json`, and installation is never executed.
- `preview_distribution`: read-only unified distribution preview (installs, updates, and `--remove` removals); the result matches CLI `library-distribute --json` and never writes.
- `preview_mcp_distribution`: read-only MCP write-to-harness preview; the result matches the CLI `library-mcp-distribute --json` preview and never writes.
- `list_maintenance_skills`: read-only view of the built-in maintenance Skills, their versions and their status in each harness; the result matches CLI `maintenance-skills --json`.
- `list_harness_links`: read-only list of persistent Harness category links; the result matches CLI `harness-category-links --json`.
- `preview_link_distribution`: read-only link distribution preview; the result matches CLI `library-link-distribute --json` and never executes or writes.
- `preview_library_update`: read-only batch-update preview; the result matches CLI `library-update --json`, and it never executes or writes.
- `list_local_edits`: read-only list of local edits, locally managed items, directly modified library revisions, and backups; the result matches CLI `library-local-edits --json`.
- `check_library_upstream`: read-only upstream-update check; the result matches CLI `library-upstream-check --json`.
- `get_library_skill_history`: show one library Skill's version history using the required `name` parameter and optional `variant`; the result matches CLI `library-history <name> --json`.
- `scan_library_import`: scan importable skills in a folder, ZIP, or Git URL; the result matches CLI `library-scan <source> --json`.
- `compare_library_import`: read-only comparison of same-name candidates with the latest revision of each variant, including file-level differences and both sources; the result matches CLI `library-compare <source> --json`.
- `scan_harness_skills`: read-only scan of harnesses for unmanaged skills (merged by revision fingerprint); the result matches CLI `harness-scan --json`, and no takeover tool is exposed.
- `get_library_sync_status`: read-only view of new-version S3 sync status, pending sensitive-content review, and user decisions; the result matches CLI `library-sync-status --json`.
- `list_library_sync_conflicts`: read-only list of sync conflicts; the result matches CLI `library-sync-conflicts --json`.
- `get_library_sync_conflict`: read-only detail of one sync conflict by `id`; the result matches CLI `library-sync-conflict <id> --json`.
- `get_ai_classify_status`: read-only AI auto-classification configuration status; the result matches CLI `library-ai-config --json` and never contains the key.
- `list_ai_classify_reviews`: read-only list of AI auto-classification review items; the result matches CLI `library-ai-review --json`.
- `list_library_trash`: read-only list of recycle-bin items and protection state; the result matches CLI `library-trash --json`.
- `get_library_state_history`: read-only state history for `skill` or `mcp` (exactly one); the result matches CLI `library-state-history --json`.
- `list_library_devices`: read-only list of anonymous syncing devices; the result matches CLI `library-devices --json`.
- `distribute_library_skill`, `distribute_library_links`, `distribute_library_mcp`: install library content into harnesses or remove it.
- `distribute_maintenance_skills`: install, upgrade or remove the built-in maintenance Skills; without targets it previews every available upgrade.
- `update_library_installs`, `pin_library_install`, `unpin_library_install`, `rollback_library_install`: update, pin, unpin and roll back; batch updates skip pinned installs.
- `apply_library_upstream`, `add_library_skill`, `import_library_skills`: adopt upstream updates, add a folder, and import selected skills.
- `create_draft`, `import_draft`, `get_draft`, `read_draft_file`, `write_draft_file`, `delete_draft_file`, `verify_draft`, `promote_draft`: edit content in an isolated draft, verify it, and add it to the library. Only the last step needs confirmation.
- `propose_skill_categories`: submit category suggestions for review.
- `import_library_mcp_servers`, `add_library_mcp_servers`, `fill_library_mcp_server`, `remove_library_mcp_server`: maintain the MCP library; changes to launch commands need your approval in the desktop app.
- `list_change_requests`, `get_change_request`: read-only view of approval requests and their results.

### 2. CLI Usage

```powershell
# List detected local agents
.\SkillsManager.exe list-agents

# List preset Harness detection and addition states (--json prints machine-readable output)
.\SkillsManager.exe harness-presets

# Manually add an undetected preset Harness; Cowork requires the plugin skills directory
.\SkillsManager.exe add-agent cursor
.\SkillsManager.exe add-agent claudeCowork --path "<plugin directory>\skills"

# List all discovered skills
.\SkillsManager.exe list-skills

# Inspect a GitHub / Git repository or subpath
.\SkillsManager.exe inspect https://github.com/owner/repo

# Old command: add a Git / local skill to the library (preview first, then add --confirm-code)
.\SkillsManager.exe install https://github.com/owner/repo

# Old command: once it is in the library and verified, install it to an agent
.\SkillsManager.exe install https://github.com/owner/repo --target "<Agent ID copied from list-agents>"

# Old command: remove copies installed by this program
.\SkillsManager.exe uninstall <Skill> --target "<Agent ID>"

# Launch stdio MCP server (invoked by external agents)
.\SkillsManager.exe mcp

# Back up legacy data and view the migration preview (read-only; --json prints machine-readable output)
.\SkillsManager.exe migration-preview

# Confirm the one-time migration (pass previewId; repeat --decide once per pending member)
.\SkillsManager.exe migration-confirm --preview-id <id> --decide <legacy dir>=<history|variant|separate>

# Show library migration status / show or execute rollback (without --yes it only plans)
.\SkillsManager.exe migration-status
.\SkillsManager.exe migration-rollback --yes

# List library Skills, show details, and add a folder to the library
.\SkillsManager.exe library-list [--json]
.\SkillsManager.exe library-show <name> [--json]
.\SkillsManager.exe library-add <folder> [--skill <existing Skill name>] [--json]
.\SkillsManager.exe library-scan <source> [--json]
.\SkillsManager.exe library-import <source> --select <path> [--select <path>] [--json]
.\SkillsManager.exe library-compare <source> [--select <path>] [--json]
.\SkillsManager.exe library-import <source> --select <path> --decide <path>=<history|variant|separate>[:<name>]
.\SkillsManager.exe harness-scan --json
.\SkillsManager.exe harness-takeover --select <id> [--decide <id>=variant]
.\SkillsManager.exe library-history pdf-tools --json
.\SkillsManager.exe library-recommend pdf-tools --version 1.2.0

# Categories: listing, add, rename, delete (impact is shown first when still in use; confirm with --yes)
.\SkillsManager.exe library-categories [--json]
.\SkillsManager.exe library-category-add <name>
.\SkillsManager.exe library-category-rename <old name> <new name>
.\SkillsManager.exe library-category-delete <name> [--yes]

# Set categories manually (locks them) / clear to uncategorized / unlock / filter the list
.\SkillsManager.exe library-category-set pdf-tools --category 文档 --category 效率
.\SkillsManager.exe library-category-set pdf-tools --none
.\SkillsManager.exe library-category-unlock pdf-tools
.\SkillsManager.exe library-list --category 文档
.\SkillsManager.exe library-list --uncategorized

# Verify isolated loading for Codex; record manual acceptance for a preset or custom Harness
.\SkillsManager.exe library-verify <revision> --target codex --json
.\SkillsManager.exe library-verify <revision> --target <custom Harness id> --manual passed --note "Confirmed in the target"

# Create/import drafts and list or inspect them
.\SkillsManager.exe draft-create --from <revision> --json
.\SkillsManager.exe draft-import <folder> --json
.\SkillsManager.exe draft-list --json
.\SkillsManager.exe draft-show <draft id> --json

# Verify the current draft content, then promote it as a general or dedicated variant
.\SkillsManager.exe draft-verify <draft id> --target cursor --manual passed --note "Confirmed in Cursor"
.\SkillsManager.exe draft-promote <draft id> --variant desk --target cursor --target trae --json

# Configure new-version S3 sync (credentials and password are read only from the named environment variables; --encrypt/--password-env are optional)
.\SkillsManager.exe library-sync-config --endpoint https://s3.example.com --bucket nas-skills --access-key-id-env SM_AK --secret-access-key-env SM_SK --encrypt on --password-env SM_SYNC_PASSWORD

# Test address, credentials, and bucket permission separately
.\SkillsManager.exe library-sync-test

# Adjust or disable the schedule interval (minutes; off disables)
.\SkillsManager.exe library-sync-config --interval 15
.\SkillsManager.exe library-sync-config --interval off

# Run one manual new-version sync / show status, pending review, and the pending-upload queue
.\SkillsManager.exe library-sync
.\SkillsManager.exe library-sync-status --json

# Delete into the recycle bin (version / variant / whole Skill), list, and restore
.\SkillsManager.exe library-delete pdf-tools --variant general --version 1.0.0 --json
.\SkillsManager.exe library-delete pdf-tools --variant cursor-only --json
.\SkillsManager.exe library-trash --json
.\SkillsManager.exe library-trash-restore version:pdf-tools/general/1.0.0 --json

# State history and restoration
.\SkillsManager.exe library-state-history --skill pdf-tools --json
.\SkillsManager.exe library-state-restore <entry id> --json

# Expiry purge: preview first, then confirm by preview id
.\SkillsManager.exe library-purge --json
.\SkillsManager.exe library-purge --preview-id <id> --json

# List syncing devices (anonymous) and retire a device
.\SkillsManager.exe library-devices --json
.\SkillsManager.exe library-device-retire <device id or unique prefix> --json

# Run automatic sync in the foreground (startup/change/schedule triggers; the desktop already runs it in the background)
.\SkillsManager.exe library-sync-watch --json

# Record an exclude or not-sensitive decision for a pending revision
.\SkillsManager.exe library-sync-decide <revision> --exclude
.\SkillsManager.exe library-sync-decide <revision> --not-sensitive

# Preview library Skill distribution to local Harnesses (no Harness writes), then confirm with the preview id
.\SkillsManager.exe library-install pdf-tools --target codex --target claudeCode --json
.\SkillsManager.exe library-install pdf-tools --target codex --target claudeCode --preview-id <preview id> --json
.\SkillsManager.exe library-install pdf-tools --target cursor --variant cursor=cursor-b --preview-id <preview id>

# Preview installs/updates and removals together; removals are unchecked by default and need explicit select
.\SkillsManager.exe library-distribute pdf-tools --target codex --target claudeCode --remove cursor --json
.\SkillsManager.exe library-distribute pdf-tools --target codex --target claudeCode --remove cursor --preview-id <preview id> --deselect pdf-tools@claudeCode --select pdf-tools@cursor --json
.\SkillsManager.exe library-installs --json

# Configure and run AI auto-classification; the key is read from the environment variable into the local secret store
.\SkillsManager.exe library-ai-config --endpoint https://api.example.com/v1 --model <model> --api-key-env OPENAI_API_KEY
.\SkillsManager.exe library-ai-review --json
.\SkillsManager.exe library-ai-approve pdf-tools
.\SkillsManager.exe library-ai-dismiss pdf-tools
.\SkillsManager.exe library-ai-classify pdf-tools --json

# Maintain Harness category links and preview linked distribution; uninstall suggestions are unchecked by default and need an explicit select
.\SkillsManager.exe harness-category-link opencode 开发 文档
.\SkillsManager.exe harness-category-links --json
.\SkillsManager.exe library-link-distribute --json
.\SkillsManager.exe library-link-distribute --preview-id <preview id> --select pdf-tools@opencode --json
.\SkillsManager.exe library-install-keep pdf-tools --target opencode
.\SkillsManager.exe library-install-unkeep pdf-tools --target opencode

# Pin, update, roll back, and unpin are previewed first; confirmation uses the vp- preview id
.\SkillsManager.exe library-update --skill pdf-tools --preview-id <preview id> --json
.\SkillsManager.exe library-pin pdf-tools --target codex --version 1.2.0 --json
.\SkillsManager.exe library-rollback pdf-tools --target codex --version 1.2.0 --json
.\SkillsManager.exe library-unpin pdf-tools --target codex --json

# Confirm a held-back MCP server as not sensitive (bound to the current configuration)
.\SkillsManager.exe library-sync-decide --mcp <server> --not-sensitive

# List / inspect / resolve sync conflicts (--decide is only for same-name conflicts)
.\SkillsManager.exe library-sync-conflicts --json
.\SkillsManager.exe library-sync-conflict <id> --json
.\SkillsManager.exe library-sync-resolve <id> --local
.\SkillsManager.exe library-sync-resolve <id> --remote
.\SkillsManager.exe library-sync-resolve <id> --keep
.\SkillsManager.exe library-sync-resolve <id> --delete
.\SkillsManager.exe library-sync-resolve <id> --decide separate:<new name>

# Delete a Skill from the library (Harness installs untouched, revision content kept on disk)
.\SkillsManager.exe library-delete <Skill>

# List local edits and directly modified library revisions; keep, save back, or replace as needed (a replace conflict needs exactly one choice)
.\SkillsManager.exe library-local-edits --json
.\SkillsManager.exe library-local-keep pdf-tools --target trae
.\SkillsManager.exe library-local-save pdf-tools --target trae
.\SkillsManager.exe library-distribute pdf-tools --replace trae --json
.\SkillsManager.exe library-distribute pdf-tools --replace trae --preview-id <preview id> --select pdf-tools@trae --json
.\SkillsManager.exe library-revision-import <revision>
.\SkillsManager.exe library-revision-restore <revision> --preview-id <restore preview id>

# Upstream checks are read-only; confirmation uses the up- preview id and accepts select/deselect
.\SkillsManager.exe library-upstream-check --json
.\SkillsManager.exe library-upstream-check --preview-id <preview id> --deselect <Skill>/<variant> --json

# Scan MCP servers configured in local Harnesses (read-only; --json prints machine-readable candidates)
.\SkillsManager.exe scan-mcp --json

# Import selected scan candidates (same-name different-config can be renamed with =new-name)
.\SkillsManager.exe import-mcp --select github --select "notes@<harnessId>=notes-claude"

# Add MCP servers to the library from manual JSON (--config passes JSON text directly)
.\SkillsManager.exe add-library-mcp --file .\mcp-servers.json

# List servers in the MCP library (including missingSecrets / missingLocalPaths / writable)
.\SkillsManager.exe list-library-mcp --json

# Fill local secrets and paths for a synced MCP server (secrets are read only from environment variables)
.\SkillsManager.exe library-mcp-fill github --secret env.GITHUB_TOKEN=SM_EXAMPLE_GITHUB_TOKEN --local command=C:\tools\github-mcp.exe

# Preview writing library MCP servers into harnesses (writes nothing), then confirm with the preview id; removals are unchecked by default and need an explicit --select
.\SkillsManager.exe library-mcp-distribute --target github=codex --target github=claudeCode --remove notes=trae --json
.\SkillsManager.exe library-mcp-distribute --target github=codex --target github=claudeCode --remove notes=trae --preview-id <preview id> --select notes@trae --json
.\SkillsManager.exe library-mcp-distribute --target github=qoder.ide --target github=qoder.cli --json

# List the encrypted backups taken before each change, then restore one (needs your approval in the desktop app)
.\SkillsManager.exe library-mcp-backups
.\SkillsManager.exe library-mcp-restore <backup id>

# Install the built-in maintenance Skills; without a target, preview every available upgrade
.\SkillsManager.exe maintenance-skills
.\SkillsManager.exe maintenance-skills-distribute --target skills-manager-variant=claudeCode --target skills-manager-import=claudeCode
.\SkillsManager.exe maintenance-skills-distribute
```

Library command notes: a same-named folder without `--skill` is refused instead of being merged automatically; before the library is initialized, these commands refuse and ask you to complete migration first.

## Portable Release

Build a Windows portable package:

```powershell
.\scripts\build-portable.ps1
```

The script runs:

```powershell
npm run native:build -- --no-bundle
```

The portable build outputs `src-tauri\target\release\skill-sync-manager.exe`. The `release/` folder's `SkillsManager-v<VERSION>-windows-portable.zip` is the release artifact (replace `<VERSION>` with the version from `package.json`), suitable for uploading to GitHub Releases; the root-level `SkillsManager.exe` is useful for quick local verification.

In-app self-update looks for an asset ending in `-windows-portable.zip` in the latest `mimoxh/skills_manager` Release and extracts `Skills Manager.exe` from it. Keep that naming when publishing; otherwise the app only reports the new version and cannot install it.
