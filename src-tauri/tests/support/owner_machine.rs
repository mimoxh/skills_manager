//! 综合夹具：按一台装了很多工具的机器的目录布局与数量，在隔离根目录里合成一份。
//!
//! 数量来自任务里的实测数据；内容全部是合成的。只在 Windows 上使用，
//! 因为 Devin、小米 MiMo 等目录在 `%APPDATA%` 下。
#![allow(dead_code)]

use crate::local_copy::{link_dir, Iso};
use serde_json::{json, Value};
use std::{fs, path::PathBuf};

/// `~/.agents/skills` 里只在这里有的 5 个。
pub const ONLY_SHARED: [&str; 5] = [
    "linked-only",
    "only-shared-a",
    "only-shared-b",
    "only-shared-c",
    "only-shared-d",
];
/// `~/.claude/skills` 与 `~/.agents/skills` 各有一份真实目录的 3 个。
pub const TWICE: [&str; 3] = ["alma-browser", "alma-memory", "alma-tasks"];

/// 32 个从 `~/.claude/skills` 链接到共享目录的名称。
pub fn linked_names() -> Vec<String> {
    let mut names: Vec<String> = (1..=31).map(|n| format!("tool-{n:02}")).collect();
    names.push("tool-linked".to_string());
    names
}

pub struct Owner {
    pub iso: Iso,
}

impl Owner {
    pub fn new() -> Self {
        let iso = Iso::bare();
        let shared = |name: &str| iso.home(&format!(".agents/skills/{name}"));
        let plain =
            |path: PathBuf, name: &str| iso.write_skill(&path, name, &format!("{name} 正文"));

        // 共享目录 40 个：32 个被 Claude Code 链接，3 个 alma-*，5 个只在这里；其中两个本身是链接。
        fs::create_dir_all(iso.home(".agents/skills")).unwrap();
        for name in linked_names()
            .iter()
            .map(String::as_str)
            .chain(TWICE)
            .chain(ONLY_SHARED)
        {
            match name {
                "linked-only" | "tool-linked" => {
                    let original = iso.home(&format!("originals/{name}"));
                    plain(original.clone(), name);
                    link_dir(&original, &shared(name));
                }
                _ => plain(shared(name), name),
            }
        }
        // 没有 SKILL.md 的目录不是 Skill。
        fs::create_dir_all(shared("not-a-skill/docs")).unwrap();

        // Claude Code 36 个：32 个目录联接 + 4 个真实的 alma-*。
        fs::create_dir_all(iso.home(".claude/skills")).unwrap();
        for name in linked_names() {
            link_dir(&shared(&name), &iso.home(&format!(".claude/skills/{name}")));
        }
        for name in TWICE.iter().chain(["alma-swarm"].iter()) {
            iso.write_skill(
                &iso.home(&format!(".claude/skills/{name}")),
                name,
                "Claude Code 里的另一份",
            );
        }

        // Codex 自己 1 个 + 系统内置 7 个。
        plain(iso.home(".codex/skills/alma-swarm"), "alma-swarm");
        for n in 1..=7 {
            let name = format!("system-{n}");
            plain(iso.home(&format!(".codex/skills/.system/{name}")), &name);
        }

        // OpenCode 自己的 1 个是指向共享目录的链接。
        fs::create_dir_all(iso.home(".config/opencode/skills")).unwrap();
        link_dir(
            &shared("tool-linked"),
            &iso.home(".config/opencode/skills/tool-linked"),
        );

        // Antigravity：全局目录 29 个链接，CLI 目录 2 个自己的。
        fs::create_dir_all(iso.home(".gemini/config/skills")).unwrap();
        for name in linked_names().iter().take(29) {
            link_dir(
                &shared(name),
                &iso.home(&format!(".gemini/config/skills/{name}")),
            );
        }
        for name in ["agy-one", "agy-two"] {
            plain(
                iso.home(&format!(".gemini/antigravity-cli/skills/{name}")),
                name,
            );
        }

        // Devin 实际目录存在但没有 Skill；放错位置的目录里有 1 个链接。
        fs::create_dir_all(iso.home("AppData/Roaming/devin")).unwrap();
        fs::create_dir_all(iso.home(".config/devin/skills")).unwrap();
        link_dir(
            &shared("tool-linked"),
            &iso.home(".config/devin/skills/tool-linked"),
        );

        plain(
            iso.home(".config/mimocode/skills/news-explainer"),
            "news-explainer",
        );
        for n in 1..=15 {
            let name = format!("engine-{n:02}");
            plain(
                iso.home(&format!(
                    "AppData/Roaming/Xiaomi MiMo/engine-config/skills/{name}"
                )),
                &name,
            );
        }
        fs::create_dir_all(iso.home(".config/alma/skills")).unwrap();
        plain(iso.home(".qoder/skills/qoder-one"), "qoder-one");
        plain(iso.home(".qoder-cn/skills/cn-one"), "cn-one");
        plain(iso.home(".qoder-cn/skills/cn-two"), "cn-two");
        fs::create_dir_all(iso.home(".dsh")).unwrap();
        fs::create_dir_all(iso.home("AppData/Roaming/Trae")).unwrap();
        for n in 1..=8 {
            let name = format!("cherry-{n}");
            plain(
                iso.home(&format!("AppData/Roaming/CherryStudio/Data/Skills/{name}")),
                &name,
            );
        }

        // Orca Bot 私有目录：两个有 Skill，一个是空的，另外两个没有 skills 目录。
        plain(iso.home(".orca/bots/bot/skills/bot-skill"), "bot-skill");
        fs::create_dir_all(iso.home(".orca/bots/mimo/skills")).unwrap();
        plain(
            iso.home(".orca/bots/release-notes/skills/notes-skill"),
            "notes-skill",
        );
        for name in ["docs-upkeep", "group-bot"] {
            fs::create_dir_all(iso.home(&format!(".orca/bots/{name}"))).unwrap();
        }

        // 只有桌面端，没有本地 Skills 目录。
        fs::create_dir_all(iso.home("AppData/Roaming/hermes-studio")).unwrap();
        fs::create_dir_all(iso.home("AppData/Roaming/kirocrew-desktop")).unwrap();
        // 切换工具自己的仓库，不是 Harness。
        plain(
            iso.home(".cc-switch/skills/should-not-appear"),
            "should-not-appear",
        );

        Self { iso }
    }

    /// 旧版接管过 33 个链接：内容已入库，登记表里却都写成待登记。
    pub fn with_old_link_takeovers(self) -> Self {
        let iso = &self.iso;
        let scan = iso.scan();
        let claude = iso.home(".claude/skills");
        let mut args = vec!["harness-takeover".to_string()];
        for skill in scan["skills"].as_array().unwrap() {
            let linked = skill["copies"].as_array().unwrap().iter().any(|copy| {
                !copy["link"].is_null()
                    && PathBuf::from(copy["path"].as_str().unwrap()).starts_with(&claude)
            });
            if linked {
                args.extend(["--select".into(), skill["id"].as_str().unwrap().into()]);
            }
        }
        assert_eq!(args.len(), 1 + 32 * 2, "应选中 32 个被链接的 Skill");
        args.push("--json".into());
        iso.write_json(&args.iter().map(String::as_str).collect::<Vec<_>>(), &[]);

        let file = iso.path("data/harness-takeovers.json");
        let mut registry: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        let copies = registry["copies"].as_array_mut().unwrap();
        copies.retain(|copy| {
            let path = PathBuf::from(copy["path"].as_str().unwrap());
            path.starts_with(&claude) || path.starts_with(iso.home(".config/opencode"))
        });
        assert_eq!(copies.len(), 33);
        for copy in copies {
            copy["status"] = json!("pending");
        }
        fs::write(file, serde_json::to_vec_pretty(&registry).unwrap()).unwrap();
        self
    }

    /// 旧版本机状态：18 条目标早已不在的记录（12 条分发目标 + 6 条安装记录），
    /// 外加各 1 条目标还在的；Cherry Studio 被用户隐藏。
    pub fn with_old_state(self) -> Self {
        let iso = &self.iso;
        // 负责人本机早已迁移到新版资源库；还没有时先入库一个，免得被当成待迁移的旧数据。
        if !iso.path("data/library").exists() {
            let seed = iso.path("tmp/library-seed");
            iso.write_skill(&seed, "library-seed", "资源库里的一个");
            iso.write_json(&["library-add", &seed.to_string_lossy(), "--json"], &[]);
        }
        let codex = iso.home(".codex/skills");
        let agent = format!("codex:{}", codex.display());
        let target = |key: &str, path: PathBuf| {
            json!({
                "skillKey": key, "dirName": key, "agentId": agent,
                "targetPath": path.to_string_lossy(), "method": "junction", "fingerprint": "old",
            })
        };
        let install = |key: &str, path: PathBuf| {
            json!({
                "agentId": agent, "skillId": key, "fingerprint": "old",
                "targetPath": path.to_string_lossy(), "installedAt": "2025-01-01T00:00:00Z",
            })
        };
        let mut targets: Vec<Value> = (1..=12)
            .map(|n| format!("gone-{n:02}"))
            .map(|key| target(&key, codex.join(&key)))
            .collect();
        targets.push(target("alma-swarm", codex.join("alma-swarm")));
        let mut installs: Vec<Value> = (13..=18)
            .map(|n| format!("gone-{n:02}"))
            .map(|key| install(&key, codex.join(&key)))
            .collect();
        installs.push(install("alma-swarm", codex.join("alma-swarm")));

        let file = iso.path("data/state.json");
        let mut state: Value = fs::read(&file)
            .ok()
            .map(|bytes| serde_json::from_slice(&bytes).unwrap())
            .unwrap_or_else(|| json!({}));
        state["managedTargets"] = json!(targets);
        state["installs"] = json!(installs);
        state["hiddenAgentIds"] = json!([format!(
            "cherryStudio:{}",
            iso.home("AppData/Roaming/CherryStudio/Data/Skills")
                .display()
        )]);
        fs::write(file, serde_json::to_vec_pretty(&state).unwrap()).unwrap();
        self
    }
}

/// 某个工具在列表里的那一行。
pub fn harness(listing: &Value, target: &str) -> Value {
    listing["harnesses"]
        .as_array()
        .unwrap()
        .iter()
        .find(|harness| harness["target"] == target)
        .unwrap_or_else(|| panic!("缺少 {target}：{listing:#}"))
        .clone()
}
