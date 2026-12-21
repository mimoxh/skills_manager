#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use skill_sync_manager_lib::{cli, isolation};

fn main() {
    #[cfg(debug_assertions)]
    if let Some(message) = isolation::debug_real_home_refusal() {
        cli::attach_console_if_needed(None);
        eprintln!("[skills-manager] {message}");
        std::process::exit(2);
    }

    // 确认码只交给写命令；其他命令带上它会当作未知参数。
    let args = cli::take_confirm_code(std::env::args().skip(1).collect());
    let command = args.first().map(|s| s.as_str());

    // help 不产生任何文件：先于隔离入场处理，任何状态下都不构造 AppService。
    if matches!(command, Some("--help" | "-h" | "help")) {
        cli::attach_console_if_needed(command);
        cli::print_help();
        return;
    }

    // 隔离校验先于一切初始化：失败时不写入任何文件。
    if let Err(e) = isolation::enter_from_env() {
        cli::attach_console_if_needed(command);
        eprintln!("[skills-manager] {}", e);
        std::process::exit(2);
    }

    if command == Some("isolation-clean") {
        cli::attach_console_if_needed(command);
        let Some(target) = args.get(1) else {
            eprintln!("[skills-manager] 用法: isolation-clean <隔离根目录>");
            std::process::exit(2);
        };
        match isolation::clean(std::path::Path::new(target)) {
            Ok(()) => println!("已清理隔离根目录 {}", target),
            Err(e) => {
                eprintln!("[skills-manager] {}", e);
                std::process::exit(1);
            }
        }
        return;
    }

    if command == Some("migration-preview") {
        if let Err(e) = cli::migration_preview(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("migration-confirm") {
        if let Err(e) = cli::migration_confirm(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("migration-status") {
        if let Err(e) = cli::migration_status(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("migration-rollback") {
        if let Err(e) = cli::migration_rollback(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if !args.is_empty() {
        if let Some(code) = cli::enforce_migration_gate(command) {
            std::process::exit(code);
        }
    }

    if command == Some("change-requests") {
        if let Err(e) = cli::change_requests(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("change-request") {
        if let Err(e) = cli::change_request(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-list") {
        if let Err(e) = cli::library_list(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-show") {
        if let Err(e) = cli::library_show(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-add") {
        if let Err(e) = cli::library_add(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-verify") {
        if let Err(e) = cli::library_verify(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-history") {
        if let Err(e) = cli::library_history(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-recommend") {
        if let Err(e) = cli::library_recommend(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-scan") {
        if let Err(e) = cli::library_scan(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-import") {
        if let Err(e) = cli::library_import(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-compare") {
        if let Err(e) = cli::library_compare(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("harness-scan") {
        if let Err(e) = cli::harness_scan(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("harness-takeover") {
        if let Err(e) = cli::harness_takeover(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-categories") {
        if let Err(e) = cli::library_categories(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-category-add") {
        if let Err(e) = cli::library_category_add(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-category-rename") {
        if let Err(e) = cli::library_category_rename(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-category-delete") {
        if let Err(e) = cli::library_category_delete(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-category-set") {
        if let Err(e) = cli::library_category_set(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-category-unlock") {
        if let Err(e) = cli::library_category_unlock(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-delete") {
        if let Err(e) = cli::library_delete(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("draft-import") {
        if let Err(e) = cli::draft_import(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("draft-list") {
        if let Err(e) = cli::draft_list(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("draft-show") {
        if let Err(e) = cli::draft_show(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("draft-create") {
        if let Err(e) = cli::draft_create(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("draft-verify") {
        if let Err(e) = cli::draft_verify(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("draft-promote") {
        if let Err(e) = cli::draft_promote(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-sync-config") {
        if let Err(e) = cli::library_sync_config(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-sync-test") {
        if let Err(e) = cli::library_sync_test(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-sync") {
        if let Err(e) = cli::library_sync(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-sync-status") {
        if let Err(e) = cli::library_sync_status(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-sync-decide") {
        if let Err(e) = cli::library_sync_decide(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-sync-watch") {
        if let Err(e) = cli::library_sync_watch(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-install") {
        if let Err(e) = cli::library_install(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-installs") {
        if let Err(e) = cli::library_installs(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-distribute") {
        if let Err(e) = cli::library_distribute(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("harness-category-link") {
        if let Err(e) = skill_sync_manager_lib::cli_harness_links::harness_category_link(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("harness-category-unlink") {
        if let Err(e) = skill_sync_manager_lib::cli_harness_links::harness_category_unlink(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("harness-category-links") {
        if let Err(e) = skill_sync_manager_lib::cli_harness_links::harness_category_links(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-link-distribute") {
        if let Err(e) = skill_sync_manager_lib::cli_harness_links::library_link_distribute(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-install-keep") {
        if let Err(e) = skill_sync_manager_lib::cli_harness_links::library_install_keep(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-install-unkeep") {
        if let Err(e) = skill_sync_manager_lib::cli_harness_links::library_install_unkeep(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-pin") {
        if let Err(e) = cli::library_pin(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-update") {
        if let Err(e) = cli::library_update(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-unpin") {
        if let Err(e) = cli::library_unpin(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-rollback") {
        if let Err(e) = cli::library_rollback(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-devices") {
        if let Err(e) = cli::library_devices(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-device-retire") {
        if let Err(e) = cli::library_device_retire(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-trash") {
        if let Err(e) = cli::library_trash(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-purge") {
        if let Err(e) = cli::library_purge(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-trash-restore") {
        if let Err(e) = cli::library_trash_restore(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-state-history") {
        if let Err(e) = cli::library_state_history(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-state-restore") {
        if let Err(e) = cli::library_state_restore(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-sync-conflicts") {
        if let Err(e) = cli::library_sync_conflicts(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-sync-conflict") {
        if let Err(e) = cli::library_sync_conflict(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-sync-resolve") {
        if let Err(e) = cli::library_sync_resolve(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-ai-config") {
        if let Err(e) = skill_sync_manager_lib::cli_ai_classify::library_ai_config(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-ai-review") {
        if let Err(e) = skill_sync_manager_lib::cli_ai_classify::library_ai_review(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-ai-approve") {
        if let Err(e) = skill_sync_manager_lib::cli_ai_classify::library_ai_approve(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-ai-dismiss") {
        if let Err(e) = skill_sync_manager_lib::cli_ai_classify::library_ai_dismiss(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-ai-classify") {
        if let Err(e) = skill_sync_manager_lib::cli_ai_classify::library_ai_classify(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-local-edits") {
        if let Err(e) = skill_sync_manager_lib::cli_local_edits::library_local_edits(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-local-keep") {
        if let Err(e) = skill_sync_manager_lib::cli_local_edits::library_local_keep(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-local-save") {
        if let Err(e) = skill_sync_manager_lib::cli_local_edits::library_local_save(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-revision-import") {
        if let Err(e) = skill_sync_manager_lib::cli_local_edits::library_revision_import(&args[1..])
        {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-revision-restore") {
        if let Err(e) =
            skill_sync_manager_lib::cli_local_edits::library_revision_restore(&args[1..])
        {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if command == Some("library-upstream-check") {
        if let Err(e) = cli::library_upstream_check(&args[1..]) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    for (name, run) in [
        (
            "maintenance-skills",
            skill_sync_manager_lib::maintenance_skills::cli_list as fn(&[String]) -> _,
        ),
        (
            "maintenance-skills-distribute",
            skill_sync_manager_lib::maintenance_skills::cli_distribute,
        ),
    ] {
        if command == Some(name) {
            if let Err(e) = run(&args[1..]) {
                eprintln!("[skills-manager] 错误: {}", e);
                std::process::exit(1);
            }
            return;
        }
    }

    if command == Some("library-mcp-distribute") {
        if let Err(e) =
            skill_sync_manager_lib::mcp_distribution::cli_library_mcp_distribute(&args[1..])
        {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    if !args.is_empty() {
        let service = match skill_sync_manager_lib::service::AppService::new() {
            Ok(s) => s,
            Err(e) => {
                cli::attach_console_if_needed(command);
                eprintln!("[skills-manager] 初始化失败: {}", e);
                std::process::exit(1);
            }
        };

        if let Err(e) = cli::run(service, &args) {
            eprintln!("[skills-manager] 错误: {}", e);
            std::process::exit(1);
        }
        return;
    }

    skill_sync_manager_lib::run();
}
