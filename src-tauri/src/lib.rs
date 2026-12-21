pub mod adapter;
pub mod app_update;
pub mod catalog;
pub mod catalog_index;
pub mod catalog_refresh;
pub mod change_gate;
pub mod cherry_db;
pub mod cherry_studio;
#[cfg(not(test))]
mod commands;
pub mod custom_harness;
pub mod distribution;
pub mod error;
mod external_view;
pub mod hash;
pub mod harness;
pub mod harness_category_links;
pub mod harness_takeover;
pub mod isolation;
pub mod legacy_links;
pub mod legacy_migration;
pub mod library;
pub mod library_import;
pub mod library_ai_classify;
pub mod library_categories;
pub mod library_revisions;
pub mod revision_guard;
pub mod library_drafts;
pub mod library_sync;
pub mod library_sync_conflicts;
pub mod library_deletions;
pub mod library_trash;
pub mod library_history;
pub mod library_usage;
pub mod library_samename;
pub mod library_sync_meta;
pub mod library_auto_sync;
pub mod library_sync_scan;
pub mod library_install;
pub mod install_versions;
pub mod library_recommend;
pub mod local_edits;
pub mod library_upstream;
mod maintenance;
pub mod maintenance_skills;
pub mod manifest;
pub mod mcp_adapter;
pub mod mcp_library;
pub mod mcp_config_edit;
pub mod mcp_distribution;
pub mod mcp_claude;
pub mod mcp_codex;
pub mod mcp_opencode;
pub mod mcp_service;
pub mod mcp_trae;
pub mod cli;
pub mod cli_ai_classify;
pub mod cli_harness_links;
pub mod cli_local_edits;
pub mod mcp_server;
pub mod models;
pub mod remote_source;
pub mod service;
pub mod skill_scan;
pub mod skill_update;
pub mod store;
pub mod sync;
pub mod util;
pub mod variant_verification;

// Library tests do not need the desktop bundle or its platform icons.
/// 主窗口创建：两种模式共用；隔离运行时把 WebView 数据目录放进隔离根目录。
#[cfg(not(test))]
fn create_main_window(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let config = app
        .config()
        .app
        .windows
        .iter()
        .find(|window| window.label == "main")
        .cloned()
        .ok_or("缺少主窗口配置")?;
    let mut builder = tauri::WebviewWindowBuilder::from_config(app.handle(), &config)?;
    if let Some(dir) = isolation::webview_data_dir() {
        builder = builder.data_directory(dir);
    }
    builder.build()?;
    Ok(())
}

#[cfg(not(test))]
pub fn run() {
    use commands::*;
    use service::AppService;

    if isolation::is_active() {
        if let Err(error) = isolation::desktop_isolation_support(std::env::consts::OS) {
            eprintln!("[skills_manager] {error}");
            std::process::exit(2);
        }
    }
    app_update::cleanup_previous_update();
    let context = tauri::generate_context!();

    // 有未迁移的旧版数据时进入迁移预览模式：不构造 AppService，不写状态/中枢/Harness，不启动同步。
    let locations = match legacy_migration::LegacyLocations::from_env() {
        Ok(locations) => locations,
        Err(error) => {
            eprintln!("[skills_manager] 无法定位旧版数据: {error}");
            std::process::exit(1);
        }
    };
    let requested_rollback = library::run_requested_rollback(&locations);
    // 待回退的结果作为一次性提示交给随后进入的模式（成功后通常进入迁移预览模式，旧版数据为空时进入正常模式）。
    let rollback_notice = match requested_rollback {
        Some(Ok(outcome)) => Some(outcome.notice()),
        Some(Err(error)) => Some(error),
        None => None,
    };

    let gate = match library::service_gate(&locations) {
        Ok(gate) => gate,
        Err(error) => {
            eprintln!("[skills_manager] 无法初始化新版资源库: {error}");
            std::process::exit(1);
        }
    };

    if gate == library::ServiceGate::MigrationPending {
        tauri::Builder::default()
            .plugin(tauri_plugin_dialog::init())
            .manage(MigrationStartupMode::Migration(std::sync::Arc::new(
                migration_mode::MigrationModeState {
                    locations,
                    lock: std::sync::Mutex::new(()),
                    notice: rollback_notice.clone(),
                },
            )))
            .setup(|app| create_main_window(app))
            .invoke_handler(tauri::generate_handler![
                get_migration_preview,
                confirm_migration,
                restart_app
            ])
            .run(context)
            .expect("error while running Skills Manager migration preview");
        return;
    }

    // 优雅降级：state.json 损坏等初始化失败时不 panic，打印明确提示后退出，
    // 避免桌面窗口完全不弹出且无任何说明。
    let service = match AppService::new() {
        Ok(service) => service,
        Err(error) => {
            eprintln!("[skills_manager] 初始化本地服务失败: {error}");
            eprintln!(
                "[skills_manager] 请检查数据目录下的 state.json 是否损坏，可将其重命名后重新启动。"
            );
            std::process::exit(1);
        }
    };
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(service)
        .manage(MigrationStartupMode::Normal {
            locations: locations.clone(),
            notice: rollback_notice,
        })
        // 主窗口在 setup 中按配置创建，隔离运行时可把 WebView 数据目录放进隔离根目录；
        // 正常模式在后台线程运行新版自动同步（迁移预览模式不启动）。
        .setup(move |app| {
            create_main_window(app)?;
            library_auto_sync::spawn_background(locations);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_initial_data,
            import_skill_upload,
            detect_agents,
            list_agents,
            list_harness_presets,
            add_agent,
            remove_agent,
            get_harness_verification,
            record_harness_verification,
            scan_agent_skills,
            read_agent_skill_readme,
            sync_grouped_skill,
            set_hub_skill_targets,
            list_pending_hub_skills,
            acknowledge_pending_hub_skills,
            uninstall_skill,
            uninstall_skill_from_agents,
            rollback_last,
            repair_claude_cowork_manifest,
            toggle_no_full_coverage,
            toggle_no_full_coverage_mcp,
            set_skill_tags,
            set_agent_tags,
            list_catalog_sources,
            save_catalog_source,
            refresh_catalog_source,
            start_catalog_refresh,
            get_catalog_refresh_status,
            cancel_catalog_refresh,
            search_catalog_skills,
            install_catalog_skill,
            sync_get_config,
            sync_set_config,
            sync_now,
            sync_status,
            sync_list_conflicts,
            sync_resolve_conflict,
            sync_test_connection,
            sync_gc,
            scan_mcp_servers,
            add_mcp_server,
            update_mcp_server,
            remove_mcp_server,
            toggle_mcp_server,
            sync_mcp_server,
            remove_mcp_server_from_agents,
            list_library_mcp_servers,
            fill_library_mcp_server,
            scan_mcp_import_candidates,
            import_mcp_servers,
            add_library_mcp_servers,
            inspect_remote_source,
            install_remote_source,
            install_remote_mcp,
            get_self_executable_path,
            register_self_as_mcp,
            check_skill_updates,
            update_skills_from_source,
            get_app_version,
            check_app_update,
            install_app_update,
            restart_app,
            get_migration_preview,
            get_migration_status,
            list_library_skills,
            get_library_skill,
            verify_library_revision,
            list_drafts,
            get_draft,
            create_draft,
            import_draft,
            verify_draft,
            promote_draft,
            list_library_installs,
            preview_distribution,
            confirm_distribution,
            preview_mcp_distribution,
            confirm_mcp_distribution,
            preview_install_versions,
            confirm_install_versions,
            preview_library_upstream,
            confirm_library_upstream,
            read_library_revision_file,
            get_library_skill_history,
            set_library_recommended,
            scan_library_import,
            scan_harness_skills,
            take_over_harness_skills,
            import_library_skills,
            compare_library_import,
            list_library_categories,
            add_library_category,
            rename_library_category,
            delete_library_category,
            set_library_skill_categories,
            unlock_library_skill_categories,
            get_ai_classify_config,
            save_ai_classify_config,
            list_ai_classify_reviews,
            approve_ai_classify_review,
            dismiss_ai_classify_review,
            run_ai_classify,
            get_library_sync_status,
            save_library_sync_config,
            test_library_sync_connection,
            run_library_sync,
            decide_library_sync_revision,
            list_harness_category_links,
            link_harness_categories,
            unlink_harness_categories,
            keep_library_install,
            unkeep_library_install,
            preview_link_distribution,
            confirm_link_distribution,
            list_maintenance_skills,
            preview_maintenance_skills,
            confirm_maintenance_skills,
            list_library_sync_conflicts,
            list_library_trash,
            delete_library_item,
            restore_library_trash_item,
            list_library_state_history,
            restore_library_state,
            preview_library_purge,
            confirm_library_purge,
            list_library_devices,
            retire_library_device,
            list_change_requests,
            approve_change_request,
            reject_change_request,
            resolve_library_sync_conflict,
            list_local_edits,
            keep_local_edit,
            save_local_edit,
            import_modified_revision,
            preview_revision_restore,
            confirm_revision_restore,
            get_migration_rollback_plan,
            request_migration_rollback
        ])
        .run(context)
        .expect("error while running Skills Manager");
}
