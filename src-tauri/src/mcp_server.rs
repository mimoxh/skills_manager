use crate::{
    error::{AppError, AppResult},
    models::{ConflictPolicy, McpServerConfig, McpTransport, RemoteInstallOptions, RemoteMcpInstallOptions},
    service::{AppService, LEGACY_SYNC_RETIRED_MESSAGE},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    io::{self, BufRead, Write},
};

mod external_view;
mod write_tools;

#[derive(Debug, Deserialize)]
#[allow(dead_code)]
struct JsonRpcRequest {
    jsonrpc: String,
    id: Option<Value>,
    method: String,
    #[serde(default)]
    params: Option<Value>,
}

#[derive(Debug, Serialize)]
struct JsonRpcResponse {
    jsonrpc: &'static str,
    id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<JsonRpcError>,
}

#[derive(Debug, Serialize)]
struct JsonRpcError {
    code: i64,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<Value>,
}

const MAX_STDIO_LINE_BYTES: usize = 4 * 1024 * 1024;

fn read_bounded_line<R: BufRead>(reader: &mut R, max_bytes: usize) -> io::Result<Option<String>> {
    let mut buf = Vec::new();
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            if buf.is_empty() {
                return Ok(None);
            }
            break;
        }
        if let Some(newline_pos) = available.iter().position(|&b| b == b'\n') {
            let to_take = newline_pos + 1;
            if buf.len() + to_take > max_bytes {
                reader.consume(to_take);
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "JSON-RPC request line exceeds maximum allowed size",
                ));
            }
            buf.extend_from_slice(&available[..to_take]);
            reader.consume(to_take);
            break;
        } else {
            let len = available.len();
            if buf.len() + len > max_bytes {
                reader.consume(len);
                // Drain until newline or EOF
                loop {
                    let rem = reader.fill_buf()?;
                    if rem.is_empty() {
                        break;
                    }
                    if let Some(pos) = rem.iter().position(|&b| b == b'\n') {
                        reader.consume(pos + 1);
                        break;
                    }
                    let rem_len = rem.len();
                    reader.consume(rem_len);
                }
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "JSON-RPC request line exceeds maximum allowed size",
                ));
            }
            buf.extend_from_slice(available);
            reader.consume(len);
        }
    }
    String::from_utf8(buf)
        .map(Some)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

fn agent_supports_mcp(agent: &crate::models::AgentProfile) -> bool {
    crate::harness::supports_mcp(agent)
}

fn serve(mut handle: impl FnMut(JsonRpcRequest) -> Option<JsonRpcResponse>) -> AppResult<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = stdin.lock();
    let mut writer = stdout.lock();

    loop {
        let line = match read_bounded_line(&mut reader, MAX_STDIO_LINE_BYTES) {
            Ok(Some(line)) => line,
            Ok(None) => break,
            Err(err) => {
                let resp = JsonRpcResponse {
                    jsonrpc: "2.0",
                    id: Value::Null,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32700,
                        message: format!("Parse error: {}", err),
                        data: None,
                    }),
                };
                let serialized = serde_json::to_string(&resp)?;
                writer.write_all(serialized.as_bytes())?;
                writer.write_all(b"\n")?;
                writer.flush()?;
                continue;
            }
        };

        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        match serde_json::from_str::<JsonRpcRequest>(trimmed) {
            Ok(req) => {
                if let Some(resp) = handle(req) {
                    let serialized = serde_json::to_string(&resp)?;
                    writer.write_all(serialized.as_bytes())?;
                    writer.write_all(b"\n")?;
                    writer.flush()?;
                }
            }
            Err(err) => {
                let resp = JsonRpcResponse {
                    jsonrpc: "2.0",
                    id: Value::Null,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32700,
                        message: external_view::error_text(&format!("Parse error: {}", err)),
                        data: None,
                    }),
                };
                let serialized = serde_json::to_string(&resp)?;
                writer.write_all(serialized.as_bytes())?;
                writer.write_all(b"\n")?;
                writer.flush()?;
            }
        }
    }

    Ok(())
}

pub fn run_stdio(service: AppService) -> AppResult<()> {
    serve(|req| handle_request(&service, req))
}

/// 迁移前的 stdio MCP：只响应 initialize/ping/tools/list，每次工具调用都返回错误结果，绝不构造 AppService。
pub fn run_stdio_pending_migration() -> AppResult<()> {
    eprintln!(
        "[skills-manager] {} 迁移前 MCP 服务只响应 initialize 和 tools/list，每次工具调用都会返回错误；完成迁移后请重启 MCP 服务。",
        crate::legacy_migration::PENDING_MIGRATION_MESSAGE
    );
    serve(|req| {
        respond(req, |_, _| {
            Ok(json!({
                "content": [{
                    "type": "text",
                    "text": format!("{} 完成迁移后请重启 MCP 服务。", crate::legacy_migration::PENDING_MIGRATION_MESSAGE)
                }],
                "isError": true
            }))
        })
    })
}

fn respond(
    req: JsonRpcRequest,
    call_tool: impl FnOnce(&str, &Value) -> Result<Value, JsonRpcError>,
) -> Option<JsonRpcResponse> {
    let id = match req.id {
        Some(id) => id,
        None => {
            // Notification: no response
            return None;
        }
    };

    let result = match req.method.as_str() {
        "initialize" => Ok(json!({
            "protocolVersion": "2024-11-05",
            "capabilities": {
                "tools": {
                    "listChanged": false
                }
            },
            "serverInfo": {
                "name": "skills-manager",
                "version": env!("CARGO_PKG_VERSION")
            }
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({
            "tools": all_tool_definitions()
        })),
        "tools/call" => {
            let params = req.params.unwrap_or_else(|| json!({}));
            let tool_name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let arguments = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            call_tool(tool_name, &arguments)
        }
        _ => Err(JsonRpcError {
            code: -32601,
            message: format!("Method not found: {}", req.method),
            data: None,
        }),
    };

    match result {
        Ok(val) => Some(JsonRpcResponse {
            jsonrpc: "2.0",
            id,
            result: Some(val),
            error: None,
        }),
        Err(err) => Some(JsonRpcResponse {
            jsonrpc: "2.0",
            id,
            result: None,
            error: Some(err),
        }),
    }
}

fn handle_request(service: &AppService, req: JsonRpcRequest) -> Option<JsonRpcResponse> {
    // 外部 Agent 只能从这里拿到结果：参数默认遮盖，报错不带配置内容。
    respond(req, |name, args| {
        handle_tool_call(service, name, args)
            .map(external_view::result)
            .map_err(|error| JsonRpcError {
                message: external_view::error_text(&error.message),
                ..error
            })
    })
}

fn get_tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "list_agents",
            "description": "列出当前受 Skills Manager 管理的所有 Agent 与目录路径，包含 Universal 中枢及各 Agent 是否支持 MCP",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        }),
        json!({
            "name": "list_harness_presets",
            "description": "列出 8 个预设 Harness 的识别状态、主列表归属、默认技能目录与 MCP 配置位置",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        }),
        json!({
            "name": "list_skills",
            "description": "列出所有已安装的技能及其在各 Agent 中的分布与版本",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        }),
        json!({
            "name": "inspect_source",
            "description": "探测本地目录或 GitHub 仓库中的 Skills 与 MCP 服务，并列出系统可用的目标安装目录",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "source": {
                        "type": "string",
                        "description": "GitHub 仓库地址（如 https://github.com/owner/repo 或 owner/repo）或本地路径"
                    }
                },
                "required": ["source"]
            }
        }),
        json!({
            "name": "install_skill",
            "description": "安装技能到指定 Agent 目录或 Universal 中枢。注意：如果未指定 target_agent_ids，工具会自动探测来源并返回候选目录与确认指引，请在向用户提问确认后再携带 target_agent_ids 参数调用！",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "source": {
                        "type": "string",
                        "description": "GitHub 仓库地址（支持子目录如 /tree/main/skills/foo）或本地绝对路径"
                    },
                    "target_agent_ids": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "目标 Agent ID 数组；传空数组表示仅保存到中枢，未提供则返回确认指引"
                    },
                    "to_hub": {
                        "type": "boolean",
                        "description": "兼容旧调用；仅允许 true，Skill 始终保存到中枢"
                    },
                    "conflict_policy": {
                        "type": "string",
                        "enum": ["backupOverwrite", "skip", "rename"],
                        "description": "冲突解决策略，默认为 backupOverwrite"
                    },
                    "skill_name": {
                        "type": "string",
                        "description": "在多技能仓库中指定要安装的特定技能名称"
                    }
                },
                "required": ["source"]
            }
        }),
        json!({
            "name": "uninstall_skill",
            "description": "从指定位置卸载技能。省略 agent_ids 时先请求确认，不卸载",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "skill_id": {
                        "type": "string",
                        "description": "技能名称或 ID"
                    },
                    "agent_ids": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "目标 Agent ID 数组，[] 不卸载；省略时列出安装位置，向用户确认后再传入目标 ID。指定中枢会删除原件"
                    }
                },
                "required": ["skill_id"]
            }
        }),
        json!({
            "name": "list_mcp_servers",
            "description": "列出当前系统中各 Agent 配置的 MCP 服务器列表；密钥和未确认安全的启动参数只给占位，占位不能写回",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        }),
        json!({
            "name": "list_library_mcp_servers",
            "description": "列出 MCP 资源库中的服务（只读；资源库未初始化时返回错误并提示先完成迁移）",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        }),
        json!({
            "name": "scan_mcp_import",
            "description": "扫描各 Harness 已配置的 MCP 服务，列出可导入资源库的候选（只读；密钥、本机路径和未确认安全的参数只给占位），候选与 CLI scan-mcp --json 相同；导入用 import_library_mcp_servers",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "install_mcp_server",
            "description": "配置或安装 MCP 服务到支持 MCP 的 Agent。如果未指定 agent_ids，将返回可用 MCP Agent 列表并提示向用户确认。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": {
                        "type": "string",
                        "description": "MCP 服务名称"
                    },
                    "source": {
                        "type": "string",
                        "description": "GitHub 仓库地址（可选，提供则自动探测并填充启动命令）"
                    },
                    "command": {
                        "type": "string",
                        "description": "启动命令（如 node, npx, uv, python 等）"
                    },
                    "args": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "启动参数数组"
                    },
                    "env": {
                        "type": "object",
                        "description": "环境变量键值对"
                    },
                    "agent_ids": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "要配置到的目标 Agent ID 数组"
                    },
                    "conflict_policy": {
                        "type": "string",
                        "enum": ["backupOverwrite", "skip", "rename"]
                    }
                }
            }
        }),
        json!({
            "name": "remove_mcp_server",
            "description": "从指定 Agent 中移除 MCP 服务器。省略 agent_ids 时先请求确认，不移除",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": {
                        "type": "string",
                        "description": "MCP 服务名称"
                    },
                    "agent_ids": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "目标 Agent ID 数组，[] 不移除；省略时列出配置了该服务的 Agent，向用户确认后再传入目标 ID"
                    }
                },
                "required": ["name"]
            }
        }),
        json!({
            "name": "sync_skills",
            "description": "立即触发 Skills 多设备云同步与 Universal 中枢状态刷新",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        }),
        json!({
            "name": "list_library_skills",
            "description": "列出新版资源库中的 Skill、变体、版本、修订、来源与完整性；可按分类或待分类筛选",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "category": {
                        "type": "string",
                        "description": "只列出该分类下的 Skill（与 uncategorized 互斥）"
                    },
                    "uncategorized": {
                        "type": "boolean",
                        "description": "只列出没有分类的 Skill（与 category 互斥）"
                    }
                }
            }
        }),
        json!({
            "name": "get_library_skill",
            "description": "按名称查看新版资源库中一个 Skill 的分类、变体、版本、修订、来源、完整性与文件清单",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": {
                        "type": "string",
                        "description": "资源库 Skill 名称"
                    }
                },
                "required": ["name"]
            }
        }),
        json!({
            "name": "verify_library_revision",
            "description": "按目标验证新版资源库修订的结构、内容与隔离加载结果，并按修订×目标记录",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "revision": {
                        "type": "string",
                        "description": "资源库修订指纹"
                    },
                    "target": {
                        "type": "string",
                        "description": "验证目标（预设 Harness id 或自定义 Harness id）"
                    }
                },
                "required": ["revision", "target"]
            }
        }),
        json!({
            "name": "list_drafts",
            "description": "只读列出当前草稿；不清理过期草稿，也不写入即将清理标记",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        }),
        json!({
            "name": "get_library_skill_history",
            "description": "按名称查看新版资源库中一个 Skill 的版本历史：时间、版本、修订、来源、完整性、验证状态与推荐标记",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": {
                        "type": "string",
                        "description": "资源库 Skill 名称"
                    },
                    "variant": {
                        "type": "string",
                        "description": "变体名称（可选，缺省含全部变体）"
                    }
                },
                "required": ["name"]
            }
        }),
        json!({
            "name": "scan_library_import",
            "description": "扫描文件夹、ZIP 或 Git URL 中可导入的技能（只读，默认不勾选；导入用 import_library_skills）",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "source": {
                        "type": "string",
                        "description": "文件夹、ZIP 或 Git URL"
                    }
                },
                "required": ["source"]
            }
        }),
        json!({
            "name": "scan_harness_skills",
            "description": "扫描各 Harness 中尚未管理的技能（只读，按修订指纹合并；接管请用 CLI harness-takeover 或桌面）",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        }),
        json!({
            "name": "list_library_categories",
            "description": "列出新版资源库的分类、各分类的 Skill 计数与锁定计数（只读）",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        }),
        json!({
            "name": "compare_library_import",
            "description": "比较文件夹、ZIP 或 Git URL 中同名技能与资源库各变体最新修订的文件级差异（只读；用户决定归并方式后用 import_library_skills 的 decisions 导入）",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "source": {
                        "type": "string",
                        "description": "文件夹、ZIP 或 Git URL"
                    },
                    "paths": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "只比较这些扫描路径；缺省比较全部同名项"
                    }
                },
                "required": ["source"]
            }
        }),
        json!({
            "name": "get_library_sync_status",
            "description": "查看新版 S3 同步状态、待确认敏感内容与用户决定（只读，离线计算）",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        }),
        json!({
            "name": "list_library_installs",
            "description": "只读列出本机 Harness 与资源库独立安装记录；不安装、不修改任何文件",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "skill": {
                        "type": "string",
                        "description": "只列出该 Skill 的安装记录（可选）"
                    }
                }
            }
        }),
        json!({
            "name": "match_library_variants",
            "description": "只读计算资源库 Skill 对指定 Harness 目标的变体匹配安装计划；绝不执行安装或写入",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": {
                        "type": "string",
                        "description": "资源库 Skill 名称"
                    },
                    "targets": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Harness 目标数组"
                    },
                    "choices": {
                        "type": "object",
                        "additionalProperties": { "type": "string" },
                        "description": "目标到变体名的选择（可选）"
                    }
                },
                "required": ["name", "targets"]
            }
        }),
        json!({
            "name": "preview_distribution",
            "description": "只读生成统一分发预览（安装、更新、移除），结果与 CLI library-distribute --json 相同；绝不执行或写入",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": {
                        "type": "string",
                        "description": "资源库 Skill 名称"
                    },
                    "targets": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "安装/更新目标数组（可选）"
                    },
                    "removes": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "移除目标数组（可选）"
                    },
                    "choices": {
                        "type": "object",
                        "additionalProperties": { "type": "string" },
                        "description": "目标到变体名的选择（可选）"
                    }
                },
                "required": ["name"]
            }
        }),
        json!({
            "name": "preview_mcp_distribution",
            "description": "只读生成 MCP 分发预览，结果与 CLI library-mcp-distribute --json 相同；绝不执行或写入",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "targets": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "安装/更新目标数组，每项为 <服务>=<目标>（可选）"
                    },
                    "removes": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "移除目标数组，每项为 <服务>=<目标>（可选）"
                    }
                }
            }
        }),
        json!({
            "name": "list_maintenance_skills",
            "description": "只读列出内置维护 Skill 的内容、版本与各 Harness 的安装状态，结果与 CLI maintenance-skills --json 相同",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "list_harness_links",
            "description": "只读列出 Harness 分类持续关联，结果与 CLI harness-category-links --json 相同",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "target": {
                        "type": "string",
                        "description": "目标名称（可选，缺省列出全部）"
                    }
                }
            }
        }),
        json!({
            "name": "preview_link_distribution",
            "description": "只读生成关联分类分发预览，结果与 CLI library-link-distribute --json 相同；绝不执行或写入",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "targets": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "目标名称数组（可选，缺省为全部关联目标）"
                    }
                }
            }
        }),
        json!({
            "name": "preview_library_update",
            "description": "只读生成批量更新预览，结果与 CLI library-update --json 预览相同；绝不执行或写入",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "skills": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "只包含这些 Skill 的安装记录（可选）"
                    },
                    "targets": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "只包含这些 Harness 目标（可选）"
                    }
                }
            }
        }),
        json!({
            "name": "list_library_sync_conflicts",
            "description": "列出新版同步冲突（只读，离线计算；解决请用 CLI library-sync-resolve 或桌面）",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        }),
        json!({
            "name": "get_library_sync_conflict",
            "description": "查看单个新版同步冲突详情，包含本机与全部远端候选值（只读，离线计算；解决请用 CLI library-sync-resolve 或桌面）",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": {
                        "type": "string",
                        "description": "冲突 id"
                    }
                },
                "required": ["id"]
            }
        }),
        json!({
            "name": "get_ai_classify_status",
            "description": "只读查看 AI 自动分类接口配置状态，结果与 CLI library-ai-config --json 相同；不包含密钥",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        }),
        json!({
            "name": "list_ai_classify_reviews",
            "description": "只读列出 AI 分类待审项，结果与 CLI library-ai-review --json 相同",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        }),
        json!({
            "name": "list_library_trash",
            "description": "列出资源库回收站项与保护状态（只读；恢复请用 CLI library-trash-restore 或桌面）",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        }),
        json!({
            "name": "get_library_state_history",
            "description": "查看 Skill 或 MCP 服务的状态历史（只读；恢复请用 CLI library-state-restore 或桌面）；skill 与 mcp 恰传其一",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "skill": {
                        "type": "string",
                        "description": "Skill 名称"
                    },
                    "mcp": {
                        "type": "string",
                        "description": "MCP 服务名称"
                    }
                }
            }
        }),
        json!({
            "name": "list_library_devices",
            "description": "列出参与新版同步的设备（只读，匿名；退役请用 CLI library-device-retire 或桌面）",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        }),
        json!({
            "name": "list_local_edits",
            "description": "只读列出本机修改、资源库直改、备份与导入记录，结果与 CLI library-local-edits --json 相同；绝不修改任何文件",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "skill": {
                        "type": "string",
                        "description": "只列出该 Skill 的本机修改（可选）"
                    }
                }
            }
        }),
        json!({
            "name": "check_library_upstream",
            "description": "只读检查资源库 Skill 的上游更新，结果与 CLI library-upstream-check --json 相同；绝不执行、确认或写入；采用更新用 apply_library_upstream",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "skills": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "只检查这些 Skill（可选）"
                    }
                }
            }
        }),
    ]
}

fn all_tool_definitions() -> Vec<Value> {
    let mut tools = get_tool_definitions();
    for tool in &mut tools {
        write_tools::mark_existing(tool);
    }
    tools.extend(write_tools::definitions());
    tools
}

// Only omission may select a tool's default scope. Reject the whole list on any bad ID.
fn parse_targets(args: &Value, field: &str) -> Result<Option<Vec<String>>, JsonRpcError> {
    args.get(field)
        .map(|value| Vec::<String>::deserialize(value))
        .transpose()
        .map_err(|_| invalid_params(&format!("参数 '{field}' 必须是字符串数组")))
}

fn parse_distribution_choices(args: &Value) -> Result<Vec<(String, String)>, JsonRpcError> {
    let mut choices = Vec::new();
    if let Some(value) = args.get("choices") {
        let object = value
            .as_object()
            .ok_or_else(|| invalid_params("参数 'choices' 必须是对象"))?;
        for (target, variant) in object {
            let variant = variant
                .as_str()
                .ok_or_else(|| invalid_params("参数 'choices' 的值必须是变体名字符串"))?;
            choices.push((target.clone(), variant.to_string()));
        }
    }
    Ok(choices)
}

fn handle_tool_call(service: &AppService, name: &str, args: &Value) -> Result<Value, JsonRpcError> {
    match name {
        "list_agents" => {
            let agents = service.list_agents().map_err(to_jsonrpc_err)?;
            let list: Vec<Value> = agents
                .iter()
                .map(crate::harness::agent_summary)
                .collect();
            Ok(tool_success(serde_json::to_string_pretty(&list).unwrap_or_default()))
        }
        "list_harness_presets" => {
            let presets = service.list_harness_presets().map_err(to_jsonrpc_err)?;
            Ok(tool_success(serde_json::to_string_pretty(&presets).unwrap_or_default()))
        }
        "list_library_mcp_servers" => {
            match service.list_library_mcp_servers() {
                Ok(servers) => Ok(tool_success(
                    serde_json::to_string_pretty(&servers).unwrap_or_default(),
                )),
                Err(error) => Ok(json!({
                    "content": [{"type": "text", "text": error.to_string()}],
                    "isError": true
                })),
            }
        }
        "scan_mcp_import" => {
            let (candidates, warnings) =
                service.scan_mcp_import_candidates().map_err(to_jsonrpc_err)?;
            let result = crate::mcp_library::McpScanResult {
                candidates: candidates.iter().map(Into::into).collect(),
                warnings,
            };
            Ok(tool_success(
                serde_json::to_string_pretty(&result).unwrap_or_default(),
            ))
        }
        "list_skills" => {
            let skills = service.scan_agent_skills().map_err(to_jsonrpc_err)?;
            let list: Vec<Value> = skills
                .into_iter()
                .map(|s| {
                    json!({
                        "title": s.title,
                        "description": s.best_copy.description,
                        "version": s.best_copy.version,
                        "installedAgents": s.installed_agent_ids,
                        "isUniversal": s.is_universal,
                    })
                })
                .collect();
            Ok(tool_success(serde_json::to_string_pretty(&list).unwrap_or_default()))
        }
        "inspect_source" => {
            let source = args
                .get("source")
                .and_then(|v| v.as_str())
                .ok_or_else(|| invalid_params("缺失必填参数 'source'"))?;
            let inspection = service
                .inspect_remote_source(source)
                .map_err(to_jsonrpc_err)?;
            Ok(tool_success(
                serde_json::to_string_pretty(&inspection).unwrap_or_default(),
            ))
        }
        "install_skill" => {
            let source = args
                .get("source")
                .and_then(|v| v.as_str())
                .ok_or_else(|| invalid_params("缺失必填参数 'source'"))?;

            // 未提供参数才进入确认；显式 [] 表示只保存到中枢。
            let Some(target_agent_ids) = parse_targets(args, "target_agent_ids")? else {
                let inspection = service
                    .inspect_remote_source(source)
                    .map_err(to_jsonrpc_err)?;

                let mut agent_list_text = String::new();
                for (idx, agent) in inspection.available_agents.iter().enumerate() {
                    let tag = if agent.is_hub {
                        " [推荐: Universal 中枢，多端同步]"
                    } else {
                        ""
                    };
                    agent_list_text.push_str(&format!(
                        "{}. {} (ID: \"{}\", 目录: \"{}\"){}\n",
                        idx + 1,
                        agent.name,
                        agent.id,
                        agent.skills_dir,
                        tag
                    ));
                }

                let skill_names: Vec<String> = inspection
                    .skills
                    .iter()
                    .map(|s| format!("{} (v{})", s.title, s.version.as_deref().unwrap_or("1.0.0")))
                    .collect();

                let confirmation_text = format!(
                    "【需要向用户确认安装目录】\n\
                    已识别到仓库中的技能：{}\n\n\
                    本机当前可安装的目标目录如下：\n{}\n\
                    请向用户提问：“要链接到哪些 Agent？也可以只保存到中枢。”\n\
                    在用户确认后，请再次调用 `install_skill`，并将用户选择的 ID 填入 `target_agent_ids` 参数（如 target_agent_ids: [\"{}\"]）。",
                    if skill_names.is_empty() { "待解析技能".to_string() } else { skill_names.join(", ") },
                    agent_list_text,
                    inspection.recommended_agent_ids.first().map(String::as_str).unwrap_or("universal")
                );

                return Ok(tool_confirmation(confirmation_text, json!({
                    "status": "needs_confirmation",
                    "source": source,
                    "skills": inspection.skills,
                    "availableAgents": inspection.available_agents,
                    "recommendedAgentIds": inspection.recommended_agent_ids
                })));
            };

            let to_hub = args.get("to_hub").and_then(|v| v.as_bool()).unwrap_or(true);
            let conflict_policy = parse_conflict_policy(args.get("conflict_policy"));
            let skill_name = args.get("skill_name").and_then(|v| v.as_str());

            let selected_skills = skill_name
                .map(|s| vec![s.to_string()])
                .unwrap_or_default();

            let op = crate::maintenance::SkillInstall {
                options: RemoteInstallOptions {
                    url: source.to_string(),
                    target_agent_ids,
                    conflict_policy,
                    to_hub: Some(to_hub),
                    selected_skills,
                },
            };
            write_tools::change_text(service, args, &op, |res| {
                format!(
                    "安装完成！{}\n详细结果: {}",
                    res.message,
                    serde_json::to_string_pretty(&res.results).unwrap_or_default()
                )
            })
        }
        "uninstall_skill" => {
            let skill_id = args
                .get("skill_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| invalid_params("缺失必填参数 'skill_id'"))?;

            if let Some(ids) = parse_targets(args, "agent_ids")? {
                let count = ids.len();
                let op = crate::maintenance::SkillUninstall {
                    skill: skill_id.to_string(),
                    targets: ids,
                };
                write_tools::change_text(service, args, &op, |_| {
                    format!("已从指定的 {count} 个 Agent 中卸载技能 '{skill_id}'")
                })
            } else {
                let skills = service.scan_agent_skills().map_err(to_jsonrpc_err)?;
                let target_norm = crate::util::normalize_title(skill_id);
                let matching = skills
                    .into_iter()
                    .find(|s| crate::util::normalize_title(&s.title) == target_norm);
                if let Some(s) = matching {
                    let non_hub_ids: Vec<String> = s
                        .installed_agent_ids
                        .iter()
                        .filter(|id| !id.starts_with("universal:"))
                        .cloned()
                        .collect();
                    let target_ids = if non_hub_ids.is_empty() {
                        s.installed_agent_ids.clone()
                    } else {
                        non_hub_ids
                    };
                    let mut locations = Vec::new();
                    let installed = s.installed_agent_ids.iter().map(|id| {
                        let name = s.copies.iter().find(|c| &c.agent_id == id)
                            .map(|c| &c.agent_name).unwrap_or(id);
                        let is_hub = id.starts_with("universal:");
                        let label = if is_hub { "（中枢）" } else { "" };
                        locations.push(format!("- {name}{label} [{id}]"));
                        json!({"id": id, "name": name, "isHub": is_hub})
                    }).collect::<Vec<_>>();
                    let prompt = format!(
                        "技能 '{}' 安装在以下位置：\n{}\n卸载中枢副本会删除原件。请向用户确认卸载位置后，带上 agent_ids 再调用 uninstall_skill。",
                        s.title, locations.join("\n")
                    );
                    Ok(tool_confirmation(prompt, json!({
                        "status": "needs_confirmation",
                        "skill": s.title,
                        "installedAgents": installed,
                        "recommendedAgentIds": target_ids
                    })))
                } else {
                    Ok(tool_success(format!("未找到技能 '{}'，可能已被卸载", skill_id)))
                }
            }
        }
        "list_mcp_servers" => {
            let agents = service.list_agents().map_err(to_jsonrpc_err)?;
            let (servers, warnings) = service.mcp().scan_mcp_servers(&agents).map_err(to_jsonrpc_err)?;
            // 正文里夹着说明文字，统一出口认不出里面的定义，在拼接前先换好。
            let mut shown = json!(servers);
            external_view::value(&mut shown);
            let text = format!(
                "MCP 服务列表 (共 {} 项):\n{}\n{}",
                servers.len(),
                serde_json::to_string_pretty(&shown).unwrap_or_default(),
                if warnings.is_empty() {
                    String::new()
                } else {
                    format!(
                        "警告信息:\n{}",
                        external_view::error_text(&warnings.join("\n"))
                    )
                }
            );
            Ok(tool_success(text))
        }
        "install_mcp_server" => {
            let target_agent_ids = parse_targets(args, "agent_ids")?.unwrap_or_default();
            let mut name = args.get("name").and_then(|v| v.as_str()).map(ToString::to_string);
            let mut command = args.get("command").and_then(|v| v.as_str()).map(ToString::to_string);
            let mut cmd_args: Vec<String> = args
                .get("args")
                .and_then(|v| v.as_array())
                .map(|arr| arr.iter().filter_map(|v| v.as_str().map(ToString::to_string)).collect())
                .unwrap_or_default();
            let env: HashMap<String, String> = args
                .get("env")
                .and_then(|v| v.as_object())
                .map(|obj| {
                    obj.iter()
                        .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                        .collect()
                })
                .unwrap_or_default();

            // 如果提供了 source URL 且参数未齐全，尝试探测填充
            if let Some(source) = args.get("source").and_then(|v| v.as_str()) {
                if let Ok(inspection) = service.inspect_remote_source(source) {
                    if let Some(mcp) = inspection.mcp_servers.first() {
                        if name.is_none() {
                            name = Some(mcp.name.clone());
                        }
                        if command.is_none() {
                            command = mcp.command.clone();
                        }
                        if cmd_args.is_empty() {
                            cmd_args = mcp.args.clone();
                        }
                    }
                }
            }

            // 若未指定目标 Agent，返回可用 MCP Agent 列表并提示向用户确认
            if target_agent_ids.is_empty() {
                let agents = service.list_agents().map_err(to_jsonrpc_err)?;
                let mcp_agents: Vec<_> = agents
                    .into_iter()
                    .filter(agent_supports_mcp)
                    .collect();

                let mut options_text = String::new();
                for (idx, a) in mcp_agents.iter().enumerate() {
                    options_text.push_str(&format!("{}. {} (ID: \"{}\")\n", idx + 1, a.name, a.id));
                }

                let prompt_text = format!(
                    "【需要向用户确认 MCP 目标 Agent】\n\
                    待配置服务: {}\n\
                    支持 MCP 的本机 Agent 列表：\n{}\n\
                    请向用户询问：“请问要将该 MCP 服务配置到哪个/哪些 Agent？”\n\
                    获得用户确认后，带上 `agent_ids` 参数再次调用 `install_mcp_server`。",
                    name.as_deref().unwrap_or("未命名服务"),
                    options_text
                );

                return Ok(tool_confirmation(prompt_text, json!({
                    "status": "needs_confirmation",
                    "mcpName": name,
                    "availableMcpAgents": mcp_agents.into_iter().map(|a| json!({ "id": a.id, "name": a.name })).collect::<Vec<_>>()
                })));
            }

            let server_name = name.ok_or_else(|| invalid_params("缺失 MCP 服务名称 'name'"))?;
            let config = McpServerConfig {
                name: server_name,
                transport: McpTransport::Stdio,
                command,
                args: cmd_args,
                env,
                url: None,
                headers: HashMap::new(),
                disabled: false,
                timeout_sec: None,
            };

            let conflict_policy = parse_conflict_policy(args.get("conflict_policy"));
            let op = crate::maintenance::McpInstall {
                options: RemoteMcpInstallOptions {
                    config,
                    target_agent_ids,
                    conflict_policy,
                },
            };
            write_tools::change_text(service, args, &op, |results| {
                format!(
                    "MCP 服务配置完成！结果:\n{}",
                    serde_json::to_string_pretty(&results).unwrap_or_default()
                )
            })
        }
        "remove_mcp_server" => {
            let name = args
                .get("name")
                .and_then(|v| v.as_str())
                .ok_or_else(|| invalid_params("缺失必填参数 'name'"))?;

            let target_agent_ids = parse_targets(args, "agent_ids")?;
            let agents = service.list_agents().map_err(to_jsonrpc_err)?;
            if let Some(ids) = target_agent_ids {
                let op = crate::maintenance::McpUninstall {
                    name: name.to_string(),
                    targets: ids,
                };
                write_tools::change_text(service, args, &op, |results| {
                    format!(
                        "已移除 MCP 服务 '{}'。结果:\n{}",
                        name,
                        serde_json::to_string_pretty(&results).unwrap_or_default()
                    )
                })
            } else {
                let (servers, _) = service.mcp().scan_mcp_servers(&agents).map_err(to_jsonrpc_err)?;
                let matching = servers.into_iter().find(|s| s.name == name);
                if let Some(server) = matching {
                    let mut locations = Vec::new();
                    let configured = server.agent_ids.iter().map(|id| {
                        let agent_name = agents.iter().find(|a| &a.id == id)
                            .map(|a| &a.name).unwrap_or(id);
                        locations.push(format!("- {agent_name} [{id}]"));
                        json!({"id": id, "name": agent_name})
                    }).collect::<Vec<_>>();
                    let prompt = format!(
                        "以下 Agent 配置了 MCP 服务 '{name}'：\n{}\n请向用户确认移除位置后，带上 agent_ids 再调用 remove_mcp_server。",
                        locations.join("\n")
                    );
                    Ok(tool_confirmation(prompt, json!({
                        "status": "needs_confirmation",
                        "mcpName": name,
                        "configuredAgents": configured
                    })))
                } else {
                    Ok(tool_success(format!("未找到名为 '{}' 的 MCP 服务", name)))
                }
            }
        }
        "sync_skills" => {
            if service.ensure_legacy_sync_active().is_err() {
                return Ok(tool_error(LEGACY_SYNC_RETIRED_MESSAGE.to_string()));
            }
            let status = service.sync_now().map_err(to_jsonrpc_err)?;
            Ok(tool_success(format!(
                "多端同步触发完成。状态:\n{}",
                serde_json::to_string_pretty(&status).unwrap_or_default()
            )))
        }
        "list_library_skills" => {
            let category = args.get("category").and_then(|value| value.as_str());
            let uncategorized = args
                .get("uncategorized")
                .and_then(|value| value.as_bool())
                .unwrap_or(false);
            if category.is_some() && uncategorized {
                return Err(invalid_params(
                    "参数 'category' 与 'uncategorized' 只能二选一",
                ));
            }
            let filter = if uncategorized {
                crate::library_categories::CategoryFilter::Uncategorized
            } else if let Some(name) = category {
                crate::library_categories::CategoryFilter::Category(name.to_string())
            } else {
                crate::library_categories::CategoryFilter::All
            };
            let locations =
                crate::legacy_migration::LegacyLocations::from_env().map_err(to_jsonrpc_err)?;
            let listing = crate::library_categories::list_library_filtered(&locations, &filter)
                .map_err(to_jsonrpc_err)?;
            Ok(tool_success(
                serde_json::to_string_pretty(&listing).unwrap_or_default(),
            ))
        }
        "list_library_categories" => {
            let locations =
                crate::legacy_migration::LegacyLocations::from_env().map_err(to_jsonrpc_err)?;
            match crate::library_categories::list_categories(&locations) {
                Ok(listing) => Ok(tool_success(
                    serde_json::to_string_pretty(&listing).unwrap_or_default(),
                )),
                Err(error) => Ok(json!({
                    "content": [{"type": "text", "text": error.to_string()}],
                    "isError": true
                })),
            }
        }
        "get_library_skill" => {
            let name = args
                .get("name")
                .and_then(|value| value.as_str())
                .ok_or_else(|| invalid_params("缺失必填参数 'name'"))?;
            let locations =
                crate::legacy_migration::LegacyLocations::from_env().map_err(to_jsonrpc_err)?;
            let detail = crate::library_revisions::show_library_skill(&locations, name)
                .map_err(to_jsonrpc_err)?;
            Ok(tool_success(
                serde_json::to_string_pretty(&detail).unwrap_or_default(),
            ))
        }
        "list_drafts" => {
            let locations =
                crate::legacy_migration::LegacyLocations::from_env().map_err(to_jsonrpc_err)?;
            let drafts = crate::library_drafts::list_draft_items(
                &locations,
                crate::library_drafts::draft_now(),
            )
            .map_err(to_jsonrpc_err)?;
            Ok(tool_success(
                serde_json::to_string_pretty(&json!({ "drafts": drafts })).unwrap_or_default(),
            ))
        }
        "list_library_installs" => {
            let skill = args.get("skill").and_then(|value| value.as_str());
            let locations =
                crate::legacy_migration::LegacyLocations::from_env().map_err(to_jsonrpc_err)?;
            let listing =
                crate::library_install::list_installs(&locations, skill).map_err(to_jsonrpc_err)?;
            Ok(tool_success(
                serde_json::to_string_pretty(&listing).unwrap_or_default(),
            ))
        }
        "list_local_edits" => {
            let skill = args.get("skill").and_then(|value| value.as_str());
            let locations =
                crate::legacy_migration::LegacyLocations::from_env().map_err(to_jsonrpc_err)?;
            let listing =
                crate::local_edits::list_local_edits(&locations, skill).map_err(to_jsonrpc_err)?;
            Ok(tool_success(
                serde_json::to_string_pretty(&listing).unwrap_or_default(),
            ))
        }
        "match_library_variants" => {
            let name = args
                .get("name")
                .and_then(|value| value.as_str())
                .ok_or_else(|| invalid_params("缺失必填参数 'name'"))?;
            let targets_value = args
                .get("targets")
                .ok_or_else(|| invalid_params("缺失必填参数 'targets'"))?;
            let targets = Vec::<String>::deserialize(targets_value)
                .map_err(|_| invalid_params("参数 'targets' 必须是字符串数组"))?;
            let choices = parse_distribution_choices(args)?;
            let locations =
                crate::legacy_migration::LegacyLocations::from_env().map_err(to_jsonrpc_err)?;
            let preview = crate::distribution::preview_distribution(
                &locations,
                &crate::distribution::DistributionRequest {
                    skill: name.to_string(),
                    targets,
                    removes: Vec::new(),
                    replaces: Vec::new(),
                    choices,
                    preview_id: None,
                    select: Vec::new(),
                    deselect: Vec::new(),
                },
            )
            .map_err(to_jsonrpc_err)?;
            Ok(tool_success(
                serde_json::to_string_pretty(&preview).unwrap_or_default(),
            ))
        }
        "preview_distribution" => {
            let name = args
                .get("name")
                .and_then(|value| value.as_str())
                .ok_or_else(|| invalid_params("缺失必填参数 'name'"))?;
            let targets = parse_targets(args, "targets")?.unwrap_or_default();
            let removes = parse_targets(args, "removes")?.unwrap_or_default();
            if targets.is_empty() && removes.is_empty() {
                return Ok(tool_error(
                    "参数 'targets' 与 'removes' 不能都为空".to_string(),
                ));
            }
            let choices = parse_distribution_choices(args)?;
            let locations =
                crate::legacy_migration::LegacyLocations::from_env().map_err(to_jsonrpc_err)?;
            let preview = crate::distribution::preview_distribution(
                &locations,
                &crate::distribution::DistributionRequest {
                    skill: name.to_string(),
                    targets,
                    removes,
                    replaces: Vec::new(),
                    choices,
                    preview_id: None,
                    select: Vec::new(),
                    deselect: Vec::new(),
                },
            )
            .map_err(to_jsonrpc_err)?;
            Ok(tool_success(
                serde_json::to_string_pretty(&preview).unwrap_or_default(),
            ))
        }
        "preview_mcp_distribution" => {
            let targets = parse_targets(args, "targets")?.unwrap_or_default();
            let removes = parse_targets(args, "removes")?.unwrap_or_default();
            if targets.is_empty() && removes.is_empty() {
                return Ok(tool_error(
                    "参数 'targets' 与 'removes' 不能都为空".to_string(),
                ));
            }
            let preview =
                crate::mcp_distribution::preview_mcp_distribution(service, &targets, &removes)
                    .map_err(to_jsonrpc_err)?;
            Ok(tool_success(
                serde_json::to_string_pretty(&preview).unwrap_or_default(),
            ))
        }
        "list_maintenance_skills" => {
            let locations =
                crate::legacy_migration::LegacyLocations::from_env().map_err(to_jsonrpc_err)?;
            let list = crate::maintenance_skills::list(&locations).map_err(to_jsonrpc_err)?;
            Ok(tool_success(
                serde_json::to_string_pretty(&list).unwrap_or_default(),
            ))
        }
        "list_harness_links" => {
            let target = args.get("target").and_then(|value| value.as_str());
            let locations =
                crate::legacy_migration::LegacyLocations::from_env().map_err(to_jsonrpc_err)?;
            let links = crate::harness_category_links::list_links(&locations, target)
                .map_err(to_jsonrpc_err)?;
            Ok(tool_success(
                serde_json::to_string_pretty(&links).unwrap_or_default(),
            ))
        }
        "preview_link_distribution" => {
            let targets = parse_targets(args, "targets")?.unwrap_or_default();
            let locations =
                crate::legacy_migration::LegacyLocations::from_env().map_err(to_jsonrpc_err)?;
            let preview = crate::harness_category_links::preview_link_distribution(
                &locations,
                &crate::harness_category_links::LinkDistributionRequest {
                    targets,
                    preview_id: None,
                    select: Vec::new(),
                    deselect: Vec::new(),
                },
            )
            .map_err(to_jsonrpc_err)?;
            Ok(tool_success(
                serde_json::to_string_pretty(&preview).unwrap_or_default(),
            ))
        }
        "preview_library_update" => {
            let skills = parse_targets(args, "skills")?.unwrap_or_default();
            let targets = parse_targets(args, "targets")?.unwrap_or_default();
            let locations =
                crate::legacy_migration::LegacyLocations::from_env().map_err(to_jsonrpc_err)?;
            let preview = crate::install_versions::preview_versions(
                &locations,
                &crate::install_versions::VersionRequest {
                    operation: crate::install_versions::VersionOperation::Update,
                    skills,
                    targets,
                    version: None,
                    revision: None,
                    preview_id: None,
                    select: Vec::new(),
                    deselect: Vec::new(),
                },
            )
            .map_err(to_jsonrpc_err)?;
            Ok(tool_success(
                serde_json::to_string_pretty(&preview).unwrap_or_default(),
            ))
        }
        "check_library_upstream" => {
            let skills = parse_targets(args, "skills")?.unwrap_or_default();
            let locations =
                crate::legacy_migration::LegacyLocations::from_env().map_err(to_jsonrpc_err)?;
            let preview = crate::library_upstream::preview_upstream(
                &locations,
                &crate::library_upstream::UpstreamRequest {
                    skills,
                    preview_id: None,
                    select: Vec::new(),
                    deselect: Vec::new(),
                },
            )
            .map_err(to_jsonrpc_err)?;
            Ok(tool_success(
                serde_json::to_string_pretty(&preview).unwrap_or_default(),
            ))
        }
        "verify_library_revision" => {
            let revision = args
                .get("revision")
                .and_then(|value| value.as_str())
                .ok_or_else(|| invalid_params("缺失必填参数 'revision'"))?;
            let target = args
                .get("target")
                .and_then(|value| value.as_str())
                .ok_or_else(|| invalid_params("缺失必填参数 'target'"))?;
            write_tools::change(
                service,
                args,
                &crate::maintenance::LibraryVerify {
                    revision: revision.to_string(),
                    target: target.to_string(),
                    manual: None,
                    note: None,
                },
            )
        }
        "get_library_skill_history" => {
            let name = args
                .get("name")
                .and_then(|value| value.as_str())
                .ok_or_else(|| invalid_params("缺失必填参数 'name'"))?;
            let variant = args.get("variant").and_then(|value| value.as_str());
            let locations =
                crate::legacy_migration::LegacyLocations::from_env().map_err(to_jsonrpc_err)?;
            let history = crate::library_recommend::library_history(&locations, name, variant)
                .map_err(to_jsonrpc_err)?;
            Ok(tool_success(
                serde_json::to_string_pretty(&history).unwrap_or_default(),
            ))
        }
        "scan_library_import" => {
            let source = args
                .get("source")
                .and_then(|value| value.as_str())
                .ok_or_else(|| invalid_params("缺失必填参数 'source'"))?;
            let locations =
                crate::legacy_migration::LegacyLocations::from_env().map_err(to_jsonrpc_err)?;
            match crate::library_import::scan_import(&locations, source) {
                Ok(scan) => Ok(tool_success(
                    serde_json::to_string_pretty(&scan).unwrap_or_default(),
                )),
                Err(error) => Ok(json!({
                    "content": [{"type": "text", "text": error.to_string()}],
                    "isError": true
                })),
            }
        }
        "scan_harness_skills" => {
            let locations =
                crate::legacy_migration::LegacyLocations::from_env().map_err(to_jsonrpc_err)?;
            match crate::harness_takeover::scan_harness(&locations) {
                Ok(scan) => Ok(tool_success(
                    serde_json::to_string_pretty(&scan).unwrap_or_default(),
                )),
                Err(error) => Ok(json!({
                    "content": [{"type": "text", "text": error.to_string()}],
                    "isError": true
                })),
            }
        }
        "compare_library_import" => {
            let source = args
                .get("source")
                .and_then(|value| value.as_str())
                .ok_or_else(|| invalid_params("缺失必填参数 'source'"))?;
            let paths = args
                .get("paths")
                .map(|value| Vec::<String>::deserialize(value))
                .transpose()
                .map_err(|_| invalid_params("参数 'paths' 必须是字符串数组"))?;
            let locations =
                crate::legacy_migration::LegacyLocations::from_env().map_err(to_jsonrpc_err)?;
            match crate::library_import::compare_import(&locations, source, paths.as_deref()) {
                Ok(compare) => Ok(tool_success(
                    serde_json::to_string_pretty(&compare).unwrap_or_default(),
                )),
                Err(error) => Ok(json!({
                    "content": [{"type": "text", "text": error.to_string()}],
                    "isError": true
                })),
            }
        }
        "get_library_sync_status" => {
            let locations =
                crate::legacy_migration::LegacyLocations::from_env().map_err(to_jsonrpc_err)?;
            match crate::library_sync::library_sync_status(&locations) {
                Ok(status) => Ok(tool_success(
                    serde_json::to_string_pretty(&status).unwrap_or_default(),
                )),
                Err(error) => Ok(json!({
                    "content": [{"type": "text", "text": error.to_string()}],
                    "isError": true
                })),
            }
        }
        "list_library_sync_conflicts" => {
            let locations =
                crate::legacy_migration::LegacyLocations::from_env().map_err(to_jsonrpc_err)?;
            match crate::library_sync_conflicts::list_conflicts(&locations) {
                Ok(list) => Ok(tool_success(
                    serde_json::to_string_pretty(&list).unwrap_or_default(),
                )),
                Err(error) => Ok(json!({
                    "content": [{"type": "text", "text": error.to_string()}],
                    "isError": true
                })),
            }
        }
        "list_library_trash" => {
            let locations =
                crate::legacy_migration::LegacyLocations::from_env().map_err(to_jsonrpc_err)?;
            match crate::library_trash::list_trash(&locations) {
                Ok(view) => Ok(tool_success(
                    serde_json::to_string_pretty(&view).unwrap_or_default(),
                )),
                Err(error) => Ok(json!({
                    "content": [{"type": "text", "text": error.to_string()}],
                    "isError": true
                })),
            }
        }
        "get_library_state_history" => {
            let skill = args.get("skill").and_then(|value| value.as_str());
            let mcp = args.get("mcp").and_then(|value| value.as_str());
            if skill.is_some() == mcp.is_some() {
                return Err(invalid_params("skill 与 mcp 必须恰传其一"));
            }
            let locations =
                crate::legacy_migration::LegacyLocations::from_env().map_err(to_jsonrpc_err)?;
            match crate::library_history::state_history(&locations, skill, mcp) {
                Ok(view) => Ok(tool_success(
                    serde_json::to_string_pretty(&view).unwrap_or_default(),
                )),
                Err(error) => Ok(json!({
                    "content": [{"type": "text", "text": error.to_string()}],
                    "isError": true
                })),
            }
        }
        "list_library_devices" => {
            let locations =
                crate::legacy_migration::LegacyLocations::from_env().map_err(to_jsonrpc_err)?;
            match crate::library_usage::devices_view(&locations) {
                Ok(view) => Ok(tool_success(
                    serde_json::to_string_pretty(&view).unwrap_or_default(),
                )),
                Err(error) => Ok(json!({
                    "content": [{"type": "text", "text": error.to_string()}],
                    "isError": true
                })),
            }
        }
        "get_library_sync_conflict" => {
            let id = args
                .get("id")
                .and_then(|value| value.as_str())
                .ok_or_else(|| invalid_params("缺失必填参数 'id'"))?;
            let locations =
                crate::legacy_migration::LegacyLocations::from_env().map_err(to_jsonrpc_err)?;
            match crate::library_sync_conflicts::conflict_detail(&locations, id) {
                Ok(conflict) => Ok(tool_success(
                    serde_json::to_string_pretty(&conflict).unwrap_or_default(),
                )),
                Err(error) => Ok(json!({
                    "content": [{"type": "text", "text": error.to_string()}],
                    "isError": true
                })),
            }
        }
        "get_ai_classify_status" => {
            let locations =
                crate::legacy_migration::LegacyLocations::from_env().map_err(to_jsonrpc_err)?;
            let status =
                crate::library_ai_classify::ai_config_status(&locations).map_err(to_jsonrpc_err)?;
            Ok(tool_success(
                serde_json::to_string_pretty(&status).unwrap_or_default(),
            ))
        }
        "list_ai_classify_reviews" => {
            let locations =
                crate::legacy_migration::LegacyLocations::from_env().map_err(to_jsonrpc_err)?;
            let reviews = crate::library_ai_classify::list_reviews(&locations)
                .map_err(to_jsonrpc_err)?;
            Ok(tool_success(
                serde_json::to_string_pretty(&reviews).unwrap_or_default(),
            ))
        }
        _ => write_tools::call(service, name, args).unwrap_or_else(|| {
            Err(JsonRpcError {
                code: -32601,
                message: format!("未知工具: {}", name),
                data: None,
            })
        }),
    }
}

fn tool_success(text: String) -> Value {
    json!({
        "content": [
            {
                "type": "text",
                "text": text
            }
        ],
        "isError": false
    })
}

fn tool_error(text: String) -> Value {
    json!({
        "content": [
            {
                "type": "text",
                "text": text
            }
        ],
        "isError": true
    })
}

fn tool_confirmation(prompt: String, meta: Value) -> Value {
    json!({
        "content": [
            {
                "type": "text",
                "text": prompt
            }
        ],
        "metadata": meta,
        "isError": false
    })
}

fn parse_conflict_policy(val: Option<&Value>) -> ConflictPolicy {
    match val.and_then(|v| v.as_str()) {
        Some("skip") => ConflictPolicy::Skip,
        Some("rename") => ConflictPolicy::Rename,
        _ => ConflictPolicy::BackupOverwrite,
    }
}

fn to_jsonrpc_err(err: AppError) -> JsonRpcError {
    JsonRpcError {
        code: -32000,
        message: err.to_string(),
        data: None,
    }
}

fn invalid_params(msg: &str) -> JsonRpcError {
    JsonRpcError {
        code: -32602,
        message: msg.to_string(),
        data: None,
    }
}

#[cfg(test)]
mod acceptance;

#[cfg(test)]
mod tests {
    use super::*;

    fn deletion(service: &AppService, name: &str, arguments: Value) -> Value {
        handle_request(service, JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(1)),
            method: "tools/call".into(),
            params: Some(json!({ "name": name, "arguments": arguments })),
        }).unwrap().result.unwrap()
    }

    #[test]
    fn missing_deletion_targets_keep_success_messages() {
        let service = AppService::in_memory().unwrap();
        for (tool, args, message) in [
            ("uninstall_skill", json!({"skill_id": "sm-absent"}), "未找到技能 'sm-absent'，可能已被卸载"),
            ("remove_mcp_server", json!({"name": "sm-absent"}), "未找到名为 'sm-absent' 的 MCP 服务"),
        ] {
            let result = deletion(&service, tool, args);
            assert_eq!(result["isError"], false);
            assert_eq!(result["content"][0]["text"], message);
            assert!(result.get("metadata").is_none());
        }
    }

    #[test]
    fn hub_only_uninstall_identifies_and_recommends_the_original() {
        use crate::models::{AgentProfile, AgentType};
        let service = AppService::in_memory().unwrap();
        let hub = tempfile::tempdir().unwrap();
        let path = hub.path().to_string_lossy().into_owned();
        let id = format!("universal:{path}");
        let skill = hub.path().join("hub-only");
        std::fs::create_dir(&skill).unwrap();
        std::fs::write(skill.join("SKILL.md"), "---\nname: hub-only\ndescription: d\n---\n").unwrap();
        service.add_agent(AgentProfile {
            id: id.clone(),
            name: "Test Hub".into(),
            agent_type: AgentType::Universal,
            skills_path: path,
            adapter_config: None,
            user_tags: Vec::new(),
            supports_universal: true,
        }).unwrap();
        let result = deletion(&service, "uninstall_skill", json!({"skill_id": "hub-only"}));
        let meta = &result["metadata"];
        assert_eq!(meta["installedAgents"], json!([{"id": id, "name": "Test Hub", "isHub": true}]));
        assert_eq!(meta["recommendedAgentIds"], json!([id]));
        assert!(skill.join("SKILL.md").exists());
    }

    #[test]
    fn targets_preserve_omission_empty_and_explicit_ids() {
        for field in ["target_agent_ids", "agent_ids"] {
            assert_eq!(parse_targets(&json!({}), field).unwrap(), None);
            for ids in [vec![], vec!["b".to_owned(), "a".to_owned()]] {
                let args = json!({(field): ids});
                assert_eq!(parse_targets(&args, field).unwrap(), Some(ids));
            }
        }
    }

    #[test]
    fn malformed_targets_are_invalid_params_for_every_mutation() {
        let service = AppService::in_memory().unwrap();
        let temp = tempfile::tempdir().unwrap();
        let mut failures = Vec::new();
        for (tool, field, mut args) in [
            ("install_skill", "target_agent_ids", json!({"source": temp.path()})),
            ("uninstall_skill", "agent_ids", json!({"skill_id": "missing-test-skill"})),
            ("install_mcp_server", "agent_ids", json!({"name": "test", "command": "test"})),
            ("remove_mcp_server", "agent_ids", json!({"name": "missing-test-server"})),
        ] {
            for invalid in [json!(null), json!("a"), json!(["a", 1])] {
                args[field] = invalid.clone();
                let result = handle_tool_call(&service, tool, &args);
                if !matches!(result, Err(ref e) if e.code == -32602 && e.message.contains(field)) {
                    failures.push(format!("{tool} {invalid}"));
                }
            }
        }
        assert!(failures.is_empty(), "expected -32602 for {failures:?}");
    }

    #[test]
    fn handles_initialize_and_tools_list() {
        let service = AppService::in_memory().unwrap();

        // 1. initialize
        let init_req = JsonRpcRequest {
            jsonrpc: "2.0".to_string(),
            id: Some(json!(1)),
            method: "initialize".to_string(),
            params: None,
        };
        let resp = handle_request(&service, init_req).unwrap();
        assert!(resp.error.is_none());
        assert!(resp.result.unwrap().get("serverInfo").is_some());

        // 2. tools/list
        let tools_req = JsonRpcRequest {
            jsonrpc: "2.0".to_string(),
            id: Some(json!(2)),
            method: "tools/list".to_string(),
            params: None,
        };
        let resp = handle_request(&service, tools_req).unwrap();
        let tools = resp.result.unwrap().get("tools").cloned().unwrap();
        let tools_arr = tools.as_array().unwrap();
        assert!(tools_arr.iter().any(|t| t["name"] == "install_skill"));
        assert!(tools_arr.iter().any(|t| t["name"] == "list_agents"));
    }

    #[test]
    fn install_skill_without_targets_returns_needs_confirmation() {
        let service = AppService::in_memory().unwrap();

        let temp = tempfile::tempdir().unwrap();
        let skill_dir = temp.path().join("local-skill");
        std::fs::create_dir_all(&skill_dir).unwrap();
        std::fs::write(skill_dir.join("SKILL.md"), "---\nname: Test\n---\n").unwrap();

        let req = JsonRpcRequest {
            jsonrpc: "2.0".to_string(),
            id: Some(json!(4)),
            method: "tools/call".to_string(),
            params: Some(json!({
                "name": "install_skill",
                "arguments": {
                    "source": temp.path().to_string_lossy().to_string()
                }
            })),
        };
        let resp = handle_request(&service, req).unwrap();
        let res = resp.result.unwrap();
        assert_eq!(res["isError"], false);
        let meta = &res["metadata"];
        assert_eq!(meta["status"], "needs_confirmation");
        assert!(meta["availableAgents"].is_array());
    }
}
