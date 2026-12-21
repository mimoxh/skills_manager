//! 工单 #21 CLI：AI 自动分类。

use crate::{
    cli::{attach_console_if_needed, submit},
    error::{AppError, AppResult},
    legacy_migration::LegacyLocations,
};

pub fn library_ai_config(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("library-ai-config"));
    let json = args.iter().any(|arg| arg == "--json");
    let mut options = crate::library_ai_classify::AiConfigOptions::default();
    let mut index = 0;
    while index < args.len() {
        let value = |name: &str, index: &mut usize| -> AppResult<String> {
            *index += 1;
            args.get(*index)
                .cloned()
                .ok_or_else(|| AppError::Message(format!("缺少 {name} 的值")))
        };
        match args[index].as_str() {
            "--json" => {}
            "--endpoint" => options.endpoint = Some(value("--endpoint", &mut index)?),
            "--model" => options.model = Some(value("--model", &mut index)?),
            "--api-key-env" => options.api_key_env = Some(value("--api-key-env", &mut index)?),
            "--clear-api-key" => options.clear_api_key = true,
            "--clear" => options.clear = true,
            other => return Err(AppError::Message(format!("未知参数：{other}"))),
        }
        index += 1;
    }
    let locations = LegacyLocations::from_env()?;
    let op = crate::maintenance::AiConfig { options };
    let Some(view) = submit(&locations, &op, json)? else {
        return Ok(());
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&view)?);
    } else {
        println!(
            "AI 自动分类：{}",
            if view.configured {
                "已配置"
            } else {
                "未配置"
            }
        );
        println!(
            "接口地址：{}",
            view.endpoint.as_deref().unwrap_or("（未配置）")
        );
        println!("模型：{}", view.model.as_deref().unwrap_or("（未配置）"));
        println!(
            "密钥：{}",
            if view.has_api_key {
                "已保存"
            } else {
                "未保存"
            }
        );
        println!("待审 {} 项", view.review_count);
    }
    Ok(())
}

fn one_skill_arg(args: &[String], command: &str) -> AppResult<(String, bool)> {
    let json = args.iter().any(|arg| arg == "--json");
    let mut skill = None;
    for arg in args {
        match arg.as_str() {
            "--json" => {}
            value if value.starts_with('-') => {
                return Err(AppError::Message(format!("未知参数：{value}")));
            }
            value => {
                if skill.is_some() {
                    return Err(AppError::Message(format!("多余的 Skill 参数：{value}")));
                }
                skill = Some(value.to_string());
            }
        }
    }
    let Some(skill) = skill else {
        return Err(AppError::Message(format!(
            "用法: skills-manager {command} <Skill> [--json]"
        )));
    };
    Ok((skill, json))
}

pub fn library_ai_review(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("library-ai-review"));
    let json = args.iter().any(|arg| arg == "--json");
    for arg in args {
        if arg != "--json" {
            return Err(AppError::Message(format!("未知参数：{arg}")));
        }
    }
    let locations = LegacyLocations::from_env()?;
    let listing = crate::library_ai_classify::list_reviews(&locations)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&listing)?);
    } else {
        let items = listing["items"].as_array().cloned().unwrap_or_default();
        println!("AI 待审（共 {} 项）：", items.len());
        for item in items {
            println!(
                "  {}（{}）：{}",
                item["skill"].as_str().unwrap_or(""),
                item["kind"].as_str().unwrap_or(""),
                item["reason"].as_str().unwrap_or("")
            );
        }
    }
    Ok(())
}

pub fn library_ai_approve(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("library-ai-approve"));
    let (skill, json) = one_skill_arg(args, "library-ai-approve")?;
    let locations = LegacyLocations::from_env()?;
    let op = crate::maintenance::AiApprove { skill };
    let Some(outcome) = submit(&locations, &op, json)? else {
        return Ok(());
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&outcome)?);
    } else {
        let categories = outcome["categories"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|value| value.as_str())
            .collect::<Vec<_>>()
            .join("、");
        println!(
            "已批准 {} 的 AI 分类：{}（已锁定）",
            outcome["skill"], categories
        );
    }
    Ok(())
}

pub fn library_ai_dismiss(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("library-ai-dismiss"));
    let (skill, json) = one_skill_arg(args, "library-ai-dismiss")?;
    let locations = LegacyLocations::from_env()?;
    let op = crate::maintenance::AiDismiss { skill };
    let Some(outcome) = submit(&locations, &op, json)? else {
        return Ok(());
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&outcome)?);
    } else {
        println!("已忽略 {} 的 AI 待审项", outcome["skill"]);
    }
    Ok(())
}

pub fn library_ai_classify(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("library-ai-classify"));
    let json = args.iter().any(|arg| arg == "--json");
    let mut skills = Vec::new();
    for arg in args {
        match arg.as_str() {
            "--json" => {}
            value if value.starts_with('-') => {
                return Err(AppError::Message(format!("未知参数：{value}")));
            }
            value => skills.push(value.to_string()),
        }
    }
    let locations = LegacyLocations::from_env()?;
    let op = crate::maintenance::AiClassify { skills };
    let Some(report) = submit(&locations, &op, json)? else {
        return Ok(());
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        for result in &report.results {
            match result.outcome.as_str() {
                "classified" => println!(
                    "AI 分类：{} → {}",
                    result.skill,
                    result
                        .categories
                        .as_ref()
                        .map(|categories| categories.join("、"))
                        .unwrap_or_default()
                ),
                "review" => println!(
                    "AI 分类：{} 进入待审（{}）",
                    result.skill,
                    result.reason.as_deref().unwrap_or("未直接生效")
                ),
                "skippedLocked" => println!("AI 分类：{} 已锁定，跳过", result.skill),
                "skippedCategorized" => println!(
                    "AI 分类：{} 已有分类，未重新分类；如需重新分类请先 library-category-set {} --none",
                    result.skill, result.skill
                ),
                "skippedMissing" => println!("AI 分类：{} 不存在，跳过", result.skill),
                _ => println!("AI 分类：{} {}", result.skill, result.outcome),
            }
        }
    }
    Ok(())
}
