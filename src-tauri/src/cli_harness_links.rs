//! 工单 #22 CLI：Harness ↔ 分类关联与关联分发建议。

use crate::{
    cli::{attach_console_if_needed, submit},
    error::{AppError, AppResult},
    legacy_migration::LegacyLocations,
};

fn print_json_or(
    value: &serde_json::Value,
    json: bool,
    human: impl FnOnce(&serde_json::Value),
) -> AppResult<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(value)?);
    } else {
        human(value);
    }
    Ok(())
}

fn parse_link_args(args: &[String], usage: &str) -> AppResult<(String, Vec<String>, bool)> {
    let json = args.iter().any(|arg| arg == "--json");
    let mut positional = Vec::new();
    for arg in args {
        if arg == "--json" {
            continue;
        }
        if arg.starts_with('-') {
            return Err(AppError::Message(format!("未知参数：{arg}")));
        }
        positional.push(arg.clone());
    }
    if positional.len() < 2 {
        return Err(AppError::Message(usage.to_string()));
    }
    let target = positional.remove(0);
    Ok((target, positional, json))
}

fn print_link_entry(entry: &serde_json::Value) {
    let categories = entry["linkedCategories"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|value| value.as_str())
        .collect::<Vec<_>>()
        .join("、");
    println!(
        "Harness {} 关联分类：{}",
        entry["harness"].as_str().unwrap_or(""),
        if categories.is_empty() {
            "（无）".to_string()
        } else {
            categories
        }
    );
}

pub fn harness_category_link(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("harness-category-link"));
    let (target, categories, json) = parse_link_args(
        args,
        "用法: skills-manager harness-category-link <目标> <分类>... [--json]",
    )?;
    let locations = LegacyLocations::from_env()?;
    let op = crate::maintenance::CategoryLink { target, categories };
    let Some(entry) = submit(&locations, &op, json)? else {
        return Ok(());
    };
    print_json_or(&entry, json, print_link_entry)
}

pub fn harness_category_unlink(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("harness-category-unlink"));
    let (target, categories, json) = parse_link_args(
        args,
        "用法: skills-manager harness-category-unlink <目标> <分类>... [--json]",
    )?;
    let locations = LegacyLocations::from_env()?;
    let op = crate::maintenance::CategoryUnlink { target, categories };
    let Some(entry) = submit(&locations, &op, json)? else {
        return Ok(());
    };
    print_json_or(&entry, json, print_link_entry)
}

pub fn harness_category_links(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("harness-category-links"));
    let json = args.iter().any(|arg| arg == "--json");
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
            other => return Err(AppError::Message(format!("未知参数：{other}"))),
        }
        index += 1;
    }
    let locations = LegacyLocations::from_env()?;
    let listing = crate::harness_category_links::list_links(&locations, target.as_deref())?;
    print_json_or(&listing, json, |listing| {
        let links = listing["links"].as_array().cloned().unwrap_or_default();
        println!("Harness 分类关联（共 {} 个）：", links.len());
        for link in links {
            let categories = link["categories"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|category| category["name"].as_str())
                .collect::<Vec<_>>()
                .join("、");
            println!(
                "  {}（{}）：{}",
                link["targetName"].as_str().unwrap_or(""),
                link["target"].as_str().unwrap_or(""),
                if categories.is_empty() {
                    "（无）".to_string()
                } else {
                    categories
                }
            );
        }
    })
}

fn parse_distribution_args(
    args: &[String],
) -> AppResult<crate::harness_category_links::LinkDistributionRequest> {
    let mut targets = Vec::new();
    let mut preview_id = None;
    let mut select = Vec::new();
    let mut deselect = Vec::new();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--json" => {}
            "--target" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --target 的值".into()));
                };
                targets.push(value.clone());
            }
            "--preview-id" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --preview-id 的值".into()));
                };
                preview_id = Some(value.clone());
            }
            "--select" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --select 的值".into()));
                };
                select.push(value.clone());
            }
            "--deselect" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --deselect 的值".into()));
                };
                deselect.push(value.clone());
            }
            other => return Err(AppError::Message(format!("未知参数：{other}"))),
        }
        index += 1;
    }
    if preview_id.is_none() && (!select.is_empty() || !deselect.is_empty()) {
        return Err(AppError::Message(
            "--select/--deselect 只能与 --preview-id 一起使用".to_string(),
        ));
    }
    Ok(crate::harness_category_links::LinkDistributionRequest {
        targets,
        preview_id,
        select,
        deselect,
    })
}

fn print_distribution_human(preview: &serde_json::Value) {
    let items = preview["items"].as_array().cloned().unwrap_or_default();
    let groups = preview["groups"].as_array().cloned().unwrap_or_default();
    println!("关联分发建议（共 {} 项）：", items.len());
    for group in groups {
        println!(
            "{}（{}）:",
            group["targetName"].as_str().unwrap_or(""),
            group["target"].as_str().unwrap_or("")
        );
        for id in group["items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|value| value.as_str())
        {
            let Some(item) = items.iter().find(|item| item["id"].as_str() == Some(id)) else {
                continue;
            };
            let mut line = format!(
                "  [{}] {} {} {}：{}",
                if item["defaultSelected"].as_bool().unwrap_or(false) {
                    "x"
                } else {
                    " "
                },
                item["skill"].as_str().unwrap_or(""),
                item["action"].as_str().unwrap_or(""),
                item["status"].as_str().unwrap_or(""),
                item["cause"].as_str().unwrap_or("")
            );
            if let Some(reason) = item["reason"].as_str() {
                line.push_str(&format!("；原因：{reason}"));
            }
            if let Some(result) = item["result"].as_str() {
                let result = match result {
                    "succeeded" => "成功",
                    "failed" => "失败",
                    _ => "跳过",
                };
                line.push_str(&format!("；结果：{result}"));
            }
            println!("{line}");
        }
    }
    if preview["executed"].as_bool() == Some(true) {
        println!(
            "汇总：成功 {}，跳过 {}，失败 {}",
            preview["summary"]["succeeded"].as_u64().unwrap_or(0),
            preview["summary"]["skipped"].as_u64().unwrap_or(0),
            preview["summary"]["failed"].as_u64().unwrap_or(0)
        );
    } else {
        println!(
            "确认执行请使用 --preview-id {}",
            preview["previewId"].as_str().unwrap_or("")
        );
    }
}

fn parse_keep_args(args: &[String]) -> AppResult<(String, String, bool)> {
    let mut skill: Option<String> = None;
    let mut target: Option<String> = None;
    let mut json = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--json" => json = true,
            "--target" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --target 的值".into()));
                };
                target = Some(value.clone());
            }
            other if other.starts_with('-') => {
                return Err(AppError::Message(format!("未知参数：{other}")))
            }
            other => {
                if skill.is_some() {
                    return Err(AppError::Message(format!("多余的位置参数：{other}")));
                }
                skill = Some(other.to_string());
            }
        }
        index += 1;
    }
    let Some(skill) = skill else {
        return Err(AppError::Message(
            "用法: skills-manager library-install-keep <Skill> --target <目标> [--json]".into(),
        ));
    };
    let Some(target) = target else {
        return Err(AppError::Message("缺少 --target".into()));
    };
    Ok((skill, target, json))
}

fn print_keep_human(entry: &serde_json::Value, skill: &str, kept: bool) {
    println!(
        "{} {}@{}：keptInstalls = [{}]",
        if kept { "已保留" } else { "已取消保留" },
        skill,
        entry["target"].as_str().unwrap_or_default(),
        entry["keptInstalls"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|value| value.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    );
}

fn run_keep(args: &[String], keep: bool) -> AppResult<()> {
    attach_console_if_needed(Some(if keep {
        "library-install-keep"
    } else {
        "library-install-unkeep"
    }));
    let (skill, target, json) = parse_keep_args(args)?;
    let locations = LegacyLocations::from_env()?;
    let saved = if keep {
        let op = crate::maintenance::InstallKeep {
            skill: skill.clone(),
            target,
        };
        submit(&locations, &op, json)?
    } else {
        let op = crate::maintenance::InstallUnkeep {
            skill: skill.clone(),
            target,
        };
        submit(&locations, &op, json)?
    };
    let Some(entry) = saved else {
        return Ok(());
    };
    print_json_or(&entry, json, |entry| print_keep_human(entry, &skill, keep))
}

pub fn library_install_keep(args: &[String]) -> AppResult<()> {
    run_keep(args, true)
}

pub fn library_install_unkeep(args: &[String]) -> AppResult<()> {
    run_keep(args, false)
}

pub fn library_link_distribute(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("library-link-distribute"));
    let json = args.iter().any(|arg| arg == "--json");
    let request = parse_distribution_args(args)?;
    let locations = LegacyLocations::from_env()?;
    let op = crate::maintenance::LinkDistribute {
        targets: request.targets,
        choice: crate::cli::cli_choice(request.preview_id, request.select, request.deselect),
    };
    let ctx = crate::change_gate::Ctx::new(&locations, None);
    let show = || {
        print_distribution_human(&op.preview(&ctx)?);
        Ok(())
    };
    let Some(preview) = crate::cli::submit_with(&ctx, &op, json, show)? else {
        return Ok(());
    };
    print_json_or(&preview, json, print_distribution_human)
}
