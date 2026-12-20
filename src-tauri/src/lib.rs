//! AgentOS Studio: native control plane (Tauri GUI) and native MCP server (`--mcp-stdio`).

pub mod a2a;
pub mod acp;
pub mod acp_host;
pub mod agency;
pub mod agent_limits;
pub mod agent_log;
pub mod agent_packs;
pub mod agents;
pub mod antigravity_usage;
pub mod artifact_check;
pub mod artifact_customize;
pub mod artifact_generate;
pub mod artifacts;
pub mod ask;
pub mod assign;
pub mod auto_archive;
pub mod automation;
pub mod autonomy;
pub mod autostart;
pub mod bench;
pub mod boot;
pub mod bootstrapper;
pub mod broadcast;
pub mod budget;
pub mod bus;
pub mod bus_rules;
pub mod canary;
pub mod catalog;
pub mod chat_stream;
pub mod cli_runner;
pub mod clients;
pub mod commands;
pub mod completion;
pub mod computer_use;
pub mod connect;
pub mod constitution;
pub mod constitution_gate;
pub mod context_ledger;
pub mod council;
pub mod digest;
pub mod env_repair;
pub mod escalation;
pub mod eval;
pub mod explorer;
pub mod extension_runtime;
pub mod fallback_chain;
pub mod fleet;
pub mod fleet_doctor;
pub mod fleet_report;
pub mod fork;
pub mod github;
pub mod goal_loop;
pub mod goal_outcome;
pub mod goal_supervisor;
pub mod goal_views;
pub mod goals;
pub mod handoff;
pub mod help;
pub mod hermes_engine;
pub mod hermes_surfaces;
pub mod hub_identity;
pub mod kanban;
pub mod learning;
pub mod marketplace;
pub mod mcp_manager;
pub mod mcp_stdio;
pub mod memory_index;
pub mod memory_ledger;
pub mod memory_quality;
pub mod missions;
pub mod model_layer;
pub mod model_watch;
pub mod models;
pub mod notices;
pub mod notion;
pub mod notion_goals;
pub mod notion_sync;
pub mod offline;
pub mod ops;
pub mod orchestrator;
pub mod org;
pub mod pause;
pub mod permissions;
pub mod planner;
pub mod plans;
pub mod playbook;
pub mod policy;
pub mod pr_recovery;
pub mod procs;
pub mod programs;
pub mod projects;
pub mod prompts;
pub mod provenance;
pub mod provider_health;
pub mod pty;
pub mod public_apis;
pub mod quota_grid;
pub mod receipts;
pub mod recovery;
pub mod reopen;
pub mod reports;
pub mod retention;
pub mod review_agent;
pub mod router;
pub mod routing;
pub mod screenshot_qa;
pub mod self_build;
pub mod settings;
pub mod setup_flow;
pub mod shadow;
pub mod single;
pub mod skill_bridge;
pub mod skill_proposals;
pub mod skills;
pub mod store;
pub mod stuck;
pub mod studio_read;
pub mod timeline;
pub mod tray;
pub mod troubleshooter;
pub mod updates;
pub mod usage;
pub mod vault;
pub mod workdir;
pub mod worktree;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use tauri::{Emitter, Manager};

pub fn run_gui() {
    boot::install_panic_hook();
    // A second GUI instance would double the heartbeat, the watcher and every task thread.
    if single::already_running() {
        return;
    }
    // GUI processes inherit a stale PATH; heal it once so every spawn finds the CLIs.
    let healed = procs::heal_process_path();
    let hermes = Arc::new(hermes_engine::HermesState::default());
    if let Ok(mut h) = hermes.path_healed.lock() {
        *h = healed;
    }
    let state = commands::AppState {
        settings: Mutex::new(settings::Settings::load()),
        bus: bus::BusState::default(),
        hermes: hermes.clone(),
        chat: chat_stream::ChatState::default(),
        cli: cli_runner::CliState::default(),
        pty: pty::PtyState::default(),
    };
    let pty_for_exit = state.pty.clone();
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_notification::init())
        .manage(state)
        .on_window_event(tray::on_window_event)
        .setup(move |app| {
            let handle = app.handle().clone();
            if let Ok(dir) = app.path().resource_dir() {
                help::set_resource_dir(&dir);
            }
            if let Err(e) = tray::install(&handle) {
                eprintln!("tray icon not installed; closing the window quits: {e:#}");
            } else if autostart::start_minimized(std::env::args()) {
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.hide();
                }
            }
            if let Err(e) = single::claim(handle.clone()) {
                eprintln!("single instance guard not claimed: {e:#}");
            }
            let st = app.state::<commands::AppState>();
            let root = st
                .settings
                .lock()
                .map(|s| s.vault_path())
                .unwrap_or_default();
            let v = vault::Vault::new(&root);
            // Mission bookkeeping closes bus tasks in this vault; tests never reach this line.
            vault::set_live_root(root.clone());
            // The read-only A2A endpoint listens on loopback for the life of the GUI process.
            match crate::a2a::start(crate::a2a::DEFAULT_PORT, vault::Vault::new(&root)) {
                Ok(port) => eprintln!("a2a: listening on http://127.0.0.1:{port}"),
                Err(e) => eprintln!("a2a: not started: {e:#}"),
            }
            if v.structure_ok().0 {
                if let Err(e) = bus::start_watcher(handle.clone(), &st.bus, &root) {
                    eprintln!("vault watcher not started: {e:#}");
                }
            }
            // Missions tick once a minute while the app is open. Off by default; the Missions
            // board turns it on, and it advances running work either way.
            // The scheduler starts headless workers itself, so it needs the app handle and the
            // shared worker table the board's Run now button uses.
            bus::set_host(handle.clone(), st.bus.workers.clone());
            automation::start_scheduler(root.clone());
            // Staged startup checks: streamed to the boot screen, cached for the next launch.
            let boot_handle = handle.clone();
            std::thread::spawn(move || {
                boot::run(Some(boot_handle));
            });
            // Artifacts installed as apps reopen in their own windows on every start.
            artifacts::reopen_installed(handle.clone());
            // Notification centre: questions, finished goals and blocked missions also raise a
            // Windows notification, once each, unless the owner switched them off.
            let nh = app.handle().clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(30));
                loop {
                    let now = chrono::Utc::now().timestamp();
                    if let Ok(c) = crate::store::open() {
                        for n in crate::notices::take_for_os_in(&c, now).unwrap_or_default() {
                            use tauri_plugin_notification::NotificationExt;
                            let _ = nh
                                .notification()
                                .builder()
                                .title(&n.title)
                                .body(&n.detail)
                                .show();
                        }
                    }
                    std::thread::sleep(Duration::from_secs(60));
                }
            });
            // Connection health: every 5 minutes, check the subscriptions Hermes runs on and
            // announce a provider that newly cannot run (signed out, usage limit, plugin off).
            let ph = app.handle().clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(45));
                loop {
                    let now = chrono::Utc::now().timestamp();
                    let report = crate::provider_health::check(now);
                    if let Ok(c) = crate::store::open() {
                        let fresh = crate::provider_health::record_in(&c, &report);
                        let _ = crate::provider_health::auto_heal_in(&c, &report, now, false);
                        if crate::notices::os_enabled_in(&c) {
                            for h in fresh {
                                use tauri_plugin_notification::NotificationExt;
                                let _ = ph
                                    .notification()
                                    .builder()
                                    .title(format!("{}: {}", h.label, h.state.replace('_', " ")))
                                    .body(&h.detail)
                                    .show();
                            }
                        }
                    }
                    std::thread::sleep(Duration::from_secs(300));
                }
            });
            // Autonomous repositories: every 10 minutes, start the next goal for each opted-in
            // repository with nothing in flight (off until the owner turns it on).
            let av = root.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(120));
                loop {
                    let v = crate::vault::Vault::new(&av);
                    if let Err(e) = crate::autonomy::pass(&v) {
                        eprintln!("autonomy: {e:#}");
                    }
                    std::thread::sleep(Duration::from_secs(600));
                }
            });
            // Update checks: shortly after start, then every 6 hours. New versions raise an
            // in-app event and, once per version, an OS notification.
            let upd = app.handle().clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(20));
                loop {
                    let report = updates::check_all();
                    // CLI tools update themselves under the default policy; a notification is
                    // only raised for what still needs the owner (Studio, or every product
                    // when the policy is off).
                    let auto = updates::auto_apply(&upd, &report);
                    for p in updates::take_notifications(&report) {
                        if auto.contains(&p.product) {
                            continue;
                        }
                        use tauri_plugin_notification::NotificationExt;
                        let _ = upd
                            .notification()
                            .builder()
                            .title(format!("{} update available", p.label))
                            .body(updates::notification_body(&p))
                            .show();
                    }
                    if upd.emit(updates::EV_UPDATES, &report).is_err() {
                        break;
                    }
                    std::thread::sleep(Duration::from_secs(updates::next_check_secs(&report)));
                }
            });
            // Environment repair: every five minutes, quarantine stale Hermes update leases
            // (a crashed updater leaves them behind and blocks every later update) and finish
            // Antigravity IDE plugin upgrades the IDE could not complete. Only repaired or
            // undecidable outcomes notify; a repair the IDE currently blocks stays quiet until
            // it succeeds.
            let rep = app.handle().clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(120));
                loop {
                    let report = env_repair::run_now();
                    if report.repaired + report.needs_you > 0 {
                        use tauri_plugin_notification::NotificationExt;
                        let _ = rep
                            .notification()
                            .builder()
                            .title("External update state")
                            .body(env_repair::notify_body(&report))
                            .show();
                    }
                    // Emit even a clean pass: Diagnostics shows what the last pass found.
                    if rep.emit(env_repair::EV_REPAIR, &report).is_err() {
                        break;
                    }
                    std::thread::sleep(Duration::from_secs(env_repair::INTERVAL_SECS));
                }
            });
            // Offline mode: every 60 seconds, probe the network, pin one local model while it is
            // gone and put the previous provider back when it returns. The banner and the status
            // bar read the event, so nothing in the UI polls for this.
            let off = app.handle().clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(15));
                loop {
                    let st = crate::offline::cycle();
                    if off.emit(crate::offline::EV_OFFLINE, st).is_err() {
                        break;
                    }
                    std::thread::sleep(Duration::from_secs(60));
                }
            });
            // Heartbeat: Hermes version, provider, model and MCP count every 15 seconds.
            let beat = hermes.clone();
            std::thread::spawn(move || loop {
                let status = beat.status(false);
                if handle.emit(hermes_engine::EV_STATUS, status).is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_secs(15));
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_settings,
            commands::save_settings,
            commands::check_full_stack_status,
            commands::install_or_repair_component,
            commands::setup_plan,
            commands::clients_list,
            commands::notices_list,
            commands::notices_read,
            commands::provider_health,
            commands::provider_auto_heal,
            commands::provider_autofix_log,
            commands::prompts_list,
            commands::prompt_get,
            commands::prompt_save,
            commands::prompt_delete,
            commands::prompt_compose,
            commands::prompt_refresh,
            commands::prompt_lint,
            commands::prompt_ai,
            commands::prompt_deliver,
            commands::prompt_sessions,
            commands::autonomy_status,
            commands::autonomy_settings,
            commands::autonomy_set,
            commands::autonomy_opt_in,
            commands::autonomy_pause_repo,
            commands::autonomy_run_now,
            commands::provider_fix,
            commands::client_connect,
            commands::client_disconnect,
            commands::scaffold_vault,
            commands::list_board,
            commands::read_task,
            commands::quick_mission_dispatch,
            commands::run_task_now,
            commands::move_task,
            commands::stop_worker,
            commands::list_workers,
            commands::scan_fleet,
            commands::sync_fleet_rules,
            commands::create_new_project_from_ui,
            commands::load_constitution,
            commands::toggle_law,
            commands::save_and_broadcast,
            commands::list_memory_notes,
            commands::read_note,
            commands::search_memory,
            commands::get_hermes_status,
            commands::get_provider_config,
            commands::set_active_provider,
            commands::list_available_models,
            commands::test_provider,
            commands::login_provider,
            commands::list_hermes_sessions,
            commands::load_session_messages,
            commands::rename_session,
            commands::delete_session,
            commands::export_session_to_obsidian,
            commands::get_all_mcp_servers,
            commands::add_mcp_server,
            commands::remove_mcp_server,
            commands::test_mcp_server,
            commands::trigger_mcp_oauth,
            commands::set_mcp_enabled,
            commands::sync_mcp_server,
            commands::cutover_agentos_hub,
            commands::mcp_catalog,
            commands::install_catalog_server,
            commands::gh_token,
            commands::send_chat_message,
            commands::stop_active_chat,
            commands::active_chat,
            commands::apply_code_to_file,
            commands::execute_cli_command,
            commands::kill_cli_command,
            ops::pty_spawn,
            ops::pty_write,
            ops::pty_resize,
            ops::pty_kill,
            ops::pty_list,
            ops::pty_snapshot,
            ops::check_updates,
            ops::last_update_report,
            ops::apply_update,
            ops::skip_update,
            ops::snooze_update,
            ops::clear_update_choice,
            ops::list_update_backups,
            ops::rollback_update,
            ops::update_jobs,
            ops::update_auto_apply,
            ops::set_update_auto_apply,
            ops::org_snapshot,
            ops::org_create_workspace,
            ops::org_update_workspace,
            ops::org_delete_workspace,
            ops::org_create_folder,
            ops::org_update_folder,
            ops::org_delete_folder,
            ops::org_place_chat,
            ops::org_set_chat_flags,
            ops::org_set_tags,
            ops::org_add_attachment,
            ops::org_remove_attachment,
            ops::org_context_files,
            ops::org_link_project,
            ops::gh_auth_status,
            ops::gh_login,
            ops::gh_repos,
            ops::gh_repo_for_dir,
            ops::gh_branches,
            ops::gh_commits,
            ops::gh_prs,
            ops::gh_pr_detail,
            ops::gh_pr_diff,
            ops::gh_pr_merge,
            ops::gh_pr_review,
            ops::gh_pr_create,
            ops::gh_issues,
            ops::gh_issue_detail,
            ops::gh_issue_create,
            ops::gh_comment,
            ops::gh_issue_close,
            ops::gh_runs,
            ops::gh_run_detail,
            ops::gh_run_failed_log,
            ops::gh_run_rerun,
            ops::list_policies,
            ops::set_policy,
            ops::list_audit,
            ops::open_external,
            ops::reveal_path,
            ops::explorer_checkouts,
            ops::shadow_status,
            ops::shadow_set,
            ops::shadow_set_voice_enabled,
            ops::quota_lanes,
            ops::quota_forecast,
            ops::canary_status,
            ops::canary_run_now,
            ops::fallback_chain_status,
            ops::fallback_chain_sync_now,
            ops::troubleshooter_status,
            ops::troubleshooter_run,
            ops::fleet_report_status,
            ops::fleet_report_send_now,
            ops::fleet_doctor_status,
            ops::fleet_doctor_run_now,
            ops::env_repair_status,
            ops::env_repair_run_now,
            ops::autostart_get,
            ops::autostart_set,
            ops::playbook_learned,
            ops::playbook_rebuild,
            ops::playbook_proof,
            ops::bench_status,
            ops::bench_measure,
            ops::bench_clear,
            ops::receipts_list,
            ops::receipts_verify,
            ops::public_ledger,
            ops::self_build_status,
            ops::self_build_run_candidate,
            ops::self_build_send_weekly_ship,
            ops::explorer_files,
            ops::explorer_read,
            ops::explorer_status,
            ops::explorer_diff,
            ops::explorer_search,
            ops::explorer_open_editor,
            ops::hermes_memory_view,
            ops::hermes_journey_delete,
            ops::hermes_insights,
            ops::hermes_security_audit,
            ops::hermes_cron_jobs,
            ops::hermes_cron_action,
            ops::hermes_cron_create,
            ops::hermes_profiles,
            ops::hermes_set_role_profile,
            ops::hermes_notify_target,
            ops::hermes_set_notify_target,
            ops::hermes_time_caps,
            ops::hermes_set_time_caps,
            ops::plan_prompt,
            ops::plan_run_prompt,
            ops::latest_plan,
            ops::hermes_fallback_chain,
            ops::hermes_set_fallback_chain,
            ops::hermes_credentials,
            ops::hermes_credential_action,
            ops::hermes_moa,
            ops::hermes_set_active_moa,
            ops::folder_models,
            ops::set_folder_models,
            ops::missions_parallel_per_repo,
            ops::set_missions_parallel_per_repo,
            ops::model_changes,
            ops::answer_chat_permission,
            ops::hermes_chat_transport,
            ops::set_hermes_chat_transport,
            ops::warm_hermes_chat,
            ops::approval_timeout,
            ops::set_approval_timeout,
            ops::computer_use_status,
            ops::computer_use_set_enabled,
            ops::computer_use_activity,
            ops::computer_use_screenshot,
            ops::hermes_model_aliases,
            ops::hermes_set_model_alias,
            ops::hermes_remove_model_alias,
            commands::boot_snapshot,
            commands::boot_run,
            commands::boot_logs_dir,
            commands::boot_read_log,
            commands::boot_open_logs,
            commands::list_projects,
            commands::project_sessions,
            commands::create_project,
            commands::rename_project,
            commands::archive_project,
            commands::add_project_folder,
            commands::link_branch,
            commands::fork_session,
            commands::get_chat_skills,
            commands::set_chat_skills,
            commands::list_skills,
            commands::read_skill,
            commands::search_skills,
            commands::install_skill,
            commands::remove_skill,
            commands::update_skills,
            commands::public_apis_catalog,
            commands::working_dir_default,
            commands::set_working_dir,
            commands::get_pref,
            commands::set_pref,
            artifacts::artifacts_list,
            artifacts::artifacts_create,
            artifacts::artifacts_files,
            artifacts::artifacts_read_file,
            artifacts::artifacts_write_file,
            artifacts::artifacts_site_status,
            artifacts::artifacts_set_site,
            artifacts::artifacts_set_domain,
            artifacts::artifacts_publish,
            artifacts::artifacts_remove,
            artifacts::artifacts_preview_window,
            artifacts::artifacts_install_window,
            artifacts::artifacts_uninstall,
            artifacts::artifacts_installed,
            artifacts::artifacts_validate,
            artifacts::artifacts_customize_agents,
            artifacts::artifacts_customize,
            artifacts::artifacts_customize_apply,
            artifacts::artifacts_preview_url,
            commands::ci_badge,
            commands::memory_ledger,
            commands::memory_recent,
            commands::memory_notes,
            commands::extract_lessons,
            commands::memory_quality_last,
            commands::memory_quality_run,
            commands::memory_quality_schedule,
            commands::create_mission,
            commands::list_missions,
            commands::mission_detail,
            commands::escalation_detail,
            commands::goal_create,
            commands::goals_list,
            commands::goal_detail,
            commands::goal_set_autonomy,
            commands::goal_delete,
            commands::autonomy_defaults,
            commands::set_repo_autonomy,
            commands::goal_plan,
            commands::goal_approve_plan,
            commands::goal_reopen,
            commands::goal_resume,
            commands::program_create,
            commands::programs_list,
            commands::program_detail,
            commands::program_plan,
            commands::program_approve_plan,
            commands::program_set_status,
            commands::program_remember,
            commands::program_memory_edit,
            commands::program_memory_pin,
            commands::program_memory_forget,
            commands::program_export,
            commands::escalations_list,
            commands::escalation_answer,
            commands::escalation_settings,
            commands::set_escalation_timeout,
            commands::digest_now,
            commands::digest_settings,
            commands::set_digest_times,
            commands::digest_latest,
            commands::fleet_pause_state,
            commands::fleet_pause,
            commands::fleet_resume,
            commands::dispatch_mission,
            commands::submit_mission,
            commands::review_mission,
            commands::mission_merge_blockers,
            commands::review_with_agent,
            commands::suggest_reviewer,
            commands::merge_mission,
            commands::model_catalog,
            commands::router_suggestions,
            commands::router_verdicts,
            commands::router_scorecards,
            commands::pause_mission,
            commands::resume_mission,
            commands::export_mission_run,
            commands::routing_policy,
            commands::mission_pins,
            commands::agent_cards,
            commands::set_agent_strengths,
            commands::agy_model_get,
            commands::agy_model_set,
            commands::agent_events,
            commands::mission_kinds,
            commands::set_mission_kind,
            commands::set_mission_urgent,
            commands::mission_timeline,
            commands::timeline_missions,
            commands::eval_run,
            commands::eval_list,
            commands::router_auto,
            commands::set_router_auto,
            commands::help_docs,
            commands::offline_status,
            commands::offline_set_auto_local,
            commands::tool_policies,
            commands::set_tool_policy,
            commands::tool_policy_model,
            commands::set_scoped_tool_policy,
            commands::unattended_profile,
            commands::hub_tools,
            commands::studio_update_check,
            commands::session_usage,
            commands::provider_credits,
            commands::provider_connections,
            commands::save_provider_key,
            commands::notion_publish,
            commands::notion_pull_inbox,
            commands::notion_sync_missions,
            commands::notion_archive_board,
            commands::approve_mission,
            commands::mission_notion_authors,
            commands::notion_trusted_authors,
            commands::set_notion_trusted_authors,
            commands::notion_sync_goals,
            commands::notion_archive_goals_board,
            commands::notion_status,
            commands::automation_status,
            commands::set_automation,
            commands::automation_tick,
            commands::budget_status,
            commands::catalog_index,
            commands::capability_propose,
            commands::capability_activate,
            commands::capability_discard,
            commands::capability_installed,
            commands::capability_rollback,
            commands::capability_uninstall,
            commands::capability_export_lock,
            commands::capability_trusted_keys,
            commands::capability_set_trusted_keys,
            commands::agent_packs_installed,
            commands::bridge_status,
            commands::bridge_check,
            commands::bridge_add,
            commands::bridge_remove,
            commands::bridge_config,
            commands::bridge_set_config,
            commands::set_budget,
            commands::skill_proposals,
            commands::skill_proposal_approve,
            commands::skill_proposal_dismiss,
            commands::file_provenance,
            commands::context_events,
            commands::context_scan,
            commands::context_rerun,
            commands::context_search,
            commands::context_eval,
            commands::extension_run,
            commands::extension_register_mcp,
            commands::extension_list_runs,
            commands::orchestrator_status,
            commands::orchestrator_set,
            commands::orchestrator_archive_set,
            commands::reports_list,
            commands::reports_summary,
            commands::reports_unread,
            commands::reports_mark_read,
            ops::agency_list_intakes,
            ops::agency_create_intake,
            ops::agency_request_quote_approval,
            ops::agency_approve_quote,
            ops::agency_list_invitations,
            ops::agency_accept_invitation,
            ops::agency_start_client_goal,
            ops::agency_deliver_intake,
        ])
        .build(tauri::generate_context!())
        .expect("error while building AgentOS Studio")
        .run(move |_app, event| {
            if let tauri::RunEvent::Exit = event {
                pty::kill_all(&pty_for_exit);
            }
        });
}
