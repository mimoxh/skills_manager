#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use skill_sync_manager_lib::{cli, isolation};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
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
