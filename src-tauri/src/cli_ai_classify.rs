//! 工单 #21 CLI：AI 自动分类本机配置。

use crate::{
    cli::attach_console_if_needed,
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
    let view = crate::library_ai_classify::configure_ai(&locations, &options)?;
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
