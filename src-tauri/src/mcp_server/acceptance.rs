//! 验收测试：MCP 删除工具省略目标时先确认，不删除（规格见 .scratch/mcp-confirm-digest/spec.md）。
//! 实现时不要为了变绿修改或删除本文件；认为测试写错请回报。
//! 运行时 HOME 指向临时目录；技能和服务名唯一，碰不到真实 Agent 目录。

use super::*;
use crate::models::{AgentProfile, AgentType};
use std::{collections::BTreeSet, fs, path::Path};

const SKILL: &str = "sm-acceptance-confirm-skill";
const SERVER: &str = "sm-acceptance-confirm-mcp";
const AGENTS: [&str; 2] = ["acceptance-a", "acceptance-b"];

fn call(service: &AppService, name: &str, arguments: Value) -> Value {
    let resp = handle_request(
        service,
        JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(1)),
            method: "tools/call".into(),
            params: Some(json!({ "name": name, "arguments": arguments })),
        },
    )
    .unwrap();
    assert!(resp.error.is_none(), "{name}: {:?}", resp.error);
    resp.result.unwrap()
}

fn pending(result: &Value) -> Value {
    serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap()
}

/// 普通删除：首次调用不删任何副本，原入口回传确认码后才执行。
fn uninstall_confirmed(service: &AppService, temp: &Path, mut arguments: Value) -> Value {
    let first = pending(&call(service, "uninstall_skill", arguments.clone()));
    assert_eq!(first["status"], "needsConfirmation", "{first}");
    assert!(AGENTS.iter().all(|id| skill_kept(temp, id)), "确认前不得删除");
    arguments["confirm_code"] = first["confirmation"]["code"].clone();
    call(service, "uninstall_skill", arguments)
}

/// 涉及 MCP 启动命令：只登记申请，带任何确认码重来都不执行，由本人在桌面批准。
fn removal_approved(service: &AppService, temp: &Path, mut arguments: Value) -> Value {
    let first = pending(&call(service, "remove_mcp_server", arguments.clone()));
    assert_eq!(first["status"], "pendingApproval", "{first}");
    arguments["confirm_code"] = first["approval"]["id"].clone();
    let refused = call(service, "remove_mcp_server", arguments);
    assert_eq!(refused["isError"], true, "{refused}");
    assert!(AGENTS.iter().all(|id| server_kept(temp, id)), "批准前不得删除");
    let loc = service.locations().unwrap();
    let id = first["approval"]["id"].as_str().unwrap();
    crate::change_gate::approve(&crate::change_gate::Ctx::new(&loc, Some(service)), id).unwrap()
}

fn set(ids: &[&str]) -> BTreeSet<String> {
    ids.iter().map(|id| id.to_string()).collect()
}

/// 接受 `[{ "id": .. }]` 或 `["id"]`。
fn ids_of(list: &Value) -> BTreeSet<String> {
    list.as_array()
        .unwrap_or_else(|| panic!("expected array, got {list}"))
        .iter()
        .map(|item| item.get("id").unwrap_or(item).as_str().unwrap().to_string())
        .collect()
}

fn add_agent(service: &AppService, id: &str, skills: &Path, adapter_config: Option<Value>) {
    service
        .add_agent(AgentProfile {
            id: id.into(),
            name: id.into(),
            agent_type: AgentType::Custom,
            skills_path: skills.to_string_lossy().into_owned(),
            adapter_config,
            user_tags: Vec::new(),
            supports_universal: false,
        })
        .unwrap();
}

fn with_skill() -> (AppService, tempfile::TempDir) {
    let temp = tempfile::tempdir().unwrap();
    let service = AppService::in_memory().unwrap();
    for id in AGENTS {
        let skill = temp.path().join(id).join(SKILL);
        fs::create_dir_all(&skill).unwrap();
        fs::write(skill.join("SKILL.md"), format!("---\nname: {SKILL}\ndescription: d\n---\n")).unwrap();
        add_agent(&service, id, &temp.path().join(id), None);
    }
    (service, temp)
}

fn skill_kept(temp: &Path, id: &str) -> bool {
    temp.join(id).join(SKILL).join("SKILL.md").exists()
}

fn with_server() -> (AppService, tempfile::TempDir) {
    let temp = tempfile::tempdir().unwrap();
    let service = AppService::in_memory().unwrap();
    for id in AGENTS {
        let config = temp.path().join(format!("{id}.json"));
        let servers = json!({ "mcpServers": { (SERVER): { "command": "node", "args": ["server.js"] } } });
        fs::write(&config, servers.to_string()).unwrap();
        let adapter_config = json!({ "mcpFormat": "claude", "mcpConfigPath": config.to_string_lossy() });
        add_agent(&service, id, &temp.path().join(format!("{id}-skills")), Some(adapter_config));
    }
    (service, temp)
}

fn server_kept(temp: &Path, id: &str) -> bool {
    let text = fs::read_to_string(temp.join(format!("{id}.json"))).unwrap();
    serde_json::from_str::<Value>(&text).unwrap()["mcpServers"].get(SERVER).is_some()
}

#[test]
fn uninstall_skill_without_targets_asks_first_and_keeps_every_copy() {
    let (service, temp) = with_skill();
    let res = call(&service, "uninstall_skill", json!({ "skill_id": SKILL }));
    assert_eq!(res["isError"], false);
    assert_eq!(res["metadata"]["status"], "needs_confirmation", "{res}");
    assert_eq!(ids_of(&res["metadata"]["installedAgents"]), set(&AGENTS));
    assert_eq!(ids_of(&res["metadata"]["recommendedAgentIds"]), set(&AGENTS));
    for id in AGENTS {
        assert!(skill_kept(temp.path(), id), "{id} lost its copy");
    }
}

#[test]
fn uninstall_skill_explicit_targets_remove_only_those() {
    let (service, temp) = with_skill();
    let res = uninstall_confirmed(&service, temp.path(), json!({ "skill_id": SKILL, "agent_ids": [AGENTS[0]] }));
    assert_ne!(res["metadata"]["status"], "needs_confirmation");
    assert!(!skill_kept(temp.path(), AGENTS[0]));
    assert!(skill_kept(temp.path(), AGENTS[1]));
}

#[test]
fn uninstall_skill_empty_targets_remove_nothing() {
    let (service, temp) = with_skill();
    let res = call(&service, "uninstall_skill", json!({ "skill_id": SKILL, "agent_ids": [] }));
    assert_ne!(res["metadata"]["status"], "needs_confirmation");
    for id in AGENTS {
        assert!(skill_kept(temp.path(), id));
    }
}

#[test]
fn remove_mcp_server_without_targets_asks_first_and_keeps_every_config() {
    let (service, temp) = with_server();
    let res = call(&service, "remove_mcp_server", json!({ "name": SERVER }));
    assert_eq!(res["isError"], false);
    assert_eq!(res["metadata"]["status"], "needs_confirmation", "{res}");
    assert_eq!(ids_of(&res["metadata"]["configuredAgents"]), set(&AGENTS));
    for id in AGENTS {
        assert!(server_kept(temp.path(), id), "{id} lost {SERVER}");
    }
}

#[test]
fn remove_mcp_server_explicit_targets_remove_only_those() {
    let (service, temp) = with_server();
    let res = removal_approved(&service, temp.path(), json!({ "name": SERVER, "agent_ids": [AGENTS[0]] }));
    assert_ne!(res["metadata"]["status"], "needs_confirmation");
    assert!(!server_kept(temp.path(), AGENTS[0]));
    assert!(server_kept(temp.path(), AGENTS[1]));
}

#[test]
fn remove_mcp_server_empty_targets_remove_nothing() {
    let (service, temp) = with_server();
    let res = call(&service, "remove_mcp_server", json!({ "name": SERVER, "agent_ids": [] }));
    assert_ne!(res["metadata"]["status"], "needs_confirmation");
    for id in AGENTS {
        assert!(server_kept(temp.path(), id));
    }
}
