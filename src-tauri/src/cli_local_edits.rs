//! 工单 #19 CLI：本机修改查看、保留与存回。

use crate::{
    cli::attach_console_if_needed,
    error::{AppError, AppResult},
    legacy_migration::LegacyLocations,
};

pub fn library_local_edits(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("library-local-edits"));
    let json = args.iter().any(|arg| arg == "--json");
    let mut skill = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--json" => {}
            "--skill" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --skill 的值".into()));
                };
                skill = Some(value.clone());
            }
            other => return Err(AppError::Message(format!("未知参数：{other}"))),
        }
        index += 1;
    }
    let locations = LegacyLocations::from_env()?;
    let listing = crate::local_edits::list_local_edits(&locations, skill.as_deref())?;
    if json {
        println!("{}", serde_json::to_string_pretty(&listing)?);
        return Ok(());
    }
    println!("本机修改（共 {} 项）：", listing.installs.len());
    for entry in &listing.installs {
        println!(
            "  {} → {}（{}）：{}",
            entry.skill, entry.target_name, entry.target, entry.label
        );
        println!("    目录 {}", entry.path);
        println!("    原因 {}", entry.reason);
        if let Some(diff) = &entry.diff {
            println!(
                "    差异：新增 {}，删除 {}，修改 {}",
                diff.added.len(),
                diff.removed.len(),
                diff.modified.len()
            );
        }
        println!("    可选操作：{}", entry.options.join("、"));
    }
    if listing.installs.is_empty() {
        println!("  （无）");
    }
    Ok(())
}

fn parse_skill_target(args: &[String], usage: &str) -> AppResult<(String, String, bool)> {
    let json = args.iter().any(|arg| arg == "--json");
    let mut skill = None;
    let mut target = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--json" => {}
            "--target" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --target 的值".into()));
                };
                target = Some(value.clone());
            }
            value if value.starts_with('-') => {
                return Err(AppError::Message(format!("未知参数：{value}")))
            }
            value => {
                if skill.is_some() {
                    return Err(AppError::Message(format!("多余的 Skill 参数：{value}")));
                }
                skill = Some(value.to_string());
            }
        }
        index += 1;
    }
    let (Some(skill), Some(target)) = (skill, target) else {
        return Err(AppError::Message(usage.to_string()));
    };
    Ok((skill, target, json))
}

pub fn library_local_keep(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("library-local-keep"));
    let (skill, target, json) = parse_skill_target(
        args,
        "用法: skills-manager library-local-keep <Skill> --target <目标> [--json]",
    )?;
    let locations = LegacyLocations::from_env()?;
    let outcome = crate::local_edits::keep_local_edit(&locations, &skill, &target)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&outcome)?);
    } else {
        println!(
            "已保留 {} → {} 为本机自管；之后分发不会覆盖它",
            outcome.skill, outcome.target
        );
    }
    Ok(())
}

pub fn library_local_save(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("library-local-save"));
    let (skill, target, json) = parse_skill_target(
        args,
        "用法: skills-manager library-local-save <Skill> --target <目标> [--json]",
    )?;
    let locations = LegacyLocations::from_env()?;
    let outcome = crate::local_edits::save_local_edit(&locations, &skill, &target)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&outcome)?);
    } else {
        println!(
            "已把 {} → {} 的本机内容存回草稿 {}；验证通过后可入库",
            skill, target, outcome.draft.id
        );
    }
    Ok(())
}
