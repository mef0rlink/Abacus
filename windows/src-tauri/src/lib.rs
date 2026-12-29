pub mod commands;
pub mod composition;
pub mod quick_entry_window;
pub mod reminder_scheduler;
pub mod theme_icons;
pub mod windows_hooks;

use composition::AppComposition;
use tauri::{Manager, WindowEvent};

pub fn run() {
    // W08: Panic-free initialization with zero disk I/O before window creation.
    let app_state = AppComposition::new_default();

    // W04: Single-instance guard to prevent dual desktop windows editing the same ledger.
    let Some(_instance_guard) = windows_hooks::SingleInstanceGuard::acquire(app_state.data_dir())
    else {
        return;
    };

    let app = tauri::Builder::default()
        .manage(app_state)
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                if window.label() == "main" {
                    let state = window.state::<AppComposition>();
                    // R29: Only hide to tray when the tray icon is actually registered and active.
                    if state.should_minimize_to_tray_on_close() {
                        api.prevent_close();
                        let _ = window.hide();
                    }
                }
            }
        })
        .setup(|app| {
            let state = app.state::<AppComposition>();
            let initial_theme = state.cached_theme();
            // R30: Do not register global hotkey while locked with unsynced preferences.
            let initial_hotkey = state.effective_hotkey_enabled();

            if let Some(win) = app.get_webview_window("main") {
                windows_hooks::apply_content_protection(&win, true);
                theme_icons::apply_window_icon(&win, initial_theme);
            }

            state.start_reminder_worker();

            let h_lock = app.handle().clone();
            let h_show = app.handle().clone();
            let h_quick = app.handle().clone();
            let h_manual_lock = app.handle().clone();
            let h_exit = app.handle().clone();

            let hooks = windows_hooks::start_desktop_hooks(
                initial_theme,
                initial_hotkey,
                windows_hooks::DesktopHookCallbacks {
                    on_session_lock: Box::new(move || {
                        let st = h_lock.state::<AppComposition>();
                        let _ = commands::lock_session_and_broadcast(&h_lock, &st, true);
                    }),
                    on_show_main: Box::new(move || {
                        if let Some(win) = h_show.get_webview_window("main") {
                            let _ = win.unminimize();
                            let _ = win.show();
                            let _ = win.set_focus();
                        }
                    }),
                    on_quick_entry: Box::new(move || {
                        let st = h_quick.state::<AppComposition>();
                        let _ = quick_entry_window::open_or_focus_quick_entry_window(
                            &h_quick,
                            st.cached_theme(),
                            !st.is_unlocked(),
                        );
                    }),
                    on_manual_lock: Box::new(move || {
                        let st = h_manual_lock.state::<AppComposition>();
                        let _ = commands::lock_session_and_broadcast(&h_manual_lock, &st, false);
                    }),
                    on_exit: Box::new(move || {
                        let st = h_exit.state::<AppComposition>();
                        st.shutdown_desktop_services();
                        h_exit.exit(0);
                    }),
                },
            );
            state.set_desktop_hooks(hooks);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::p0_status,
            commands::bootstrap,
            commands::lock_session,
            commands::run_maintenance,
            commands::set_theme,
            commands::get_overview,
            commands::get_ledger_page,
            commands::get_budgets_view,
            commands::get_budget_changes,
            commands::get_statistics_view,
            commands::get_missed_expenses_for_budget,
            commands::preview_update_budget,
            commands::get_trash_view,
            commands::get_categories_view,
            commands::get_category_options,
            commands::get_budget_options,
            commands::get_quick_entry_meta,
            commands::get_funds_view,
            commands::get_pool_options,
            commands::preview_fund_recovery,
            commands::preview_extend_budget,
            commands::preview_expense_retroactive,
            commands::preview_update_transaction,
            commands::preview_soft_delete_transaction,
            commands::preview_restore_trash_group,
            commands::prepare_expense,
            commands::prepare_expense_retroactive,
            commands::prepare_income,
            commands::prepare_refund,
            commands::prepare_update_transaction,
            commands::prepare_soft_delete_transaction,
            commands::prepare_create_budget,
            commands::prepare_update_budget,
            commands::prepare_archive_budget,
            commands::prepare_extend_budget,
            commands::prepare_attach_expenses_to_budget,
            commands::preview_soft_delete_budget,
            commands::prepare_soft_delete_budget,
            commands::prepare_restore_trash_group,
            commands::preview_purge_trash_group,
            commands::prepare_purge_trash_group,
            commands::prepare_create_category,
            commands::prepare_rename_category,
            commands::prepare_delete_category,
            commands::prepare_transfer_funds,
            commands::prepare_recover_funds,
            commands::commit_plan,
            commands::save_expense,
            commands::save_expense_retroactive,
            commands::save_income,
            commands::save_refund,
            commands::save_create_budget,
            commands::save_update_budget,
            commands::save_transfer_funds,
            commands::save_create_category,
            commands::save_rename_category,
            commands::save_delete_category,
            commands::generate_onboarding_recovery_key,
            commands::complete_onboarding,
            commands::unlock_with_password,
            commands::unlock_with_recovery_key,
            commands::begin_windows_hello_unlock,
            commands::switch_unlock_method,
            commands::set_content_protected,
            commands::get_security_settings,
            commands::update_security_settings,
            commands::change_master_password,
            commands::rotate_recovery_key,
            commands::configure_backup_password,
            commands::create_manual_backup,
            commands::run_auto_backup_now,
            commands::list_directory_backups,
            commands::preview_backup,
            commands::restore_from_backup,
            commands::export_csv,
            commands::pick_directory,
            commands::pick_backup_file,
            commands::pick_save_backup_file,
            commands::pick_save_csv_file,
            commands::get_recurring_view,
            commands::catchup_recurring_rule_history,
            commands::create_recurring_rule,
            commands::preview_update_recurring_rule,
            commands::update_recurring_rule,
            commands::toggle_recurring_rule,
            commands::delete_recurring_rule,
            commands::prepare_confirm_recurring_occurrence,
            commands::skip_recurring_occurrence,
            commands::get_reminder_status,
            commands::send_test_reminder,
            commands::open_quick_entry_window,
            commands::close_quick_entry_window,
        ])
        .build(tauri::generate_context!())
        .expect("error while building Abacus desktop shell");

    app.run(|handle, event| {
        if let tauri::RunEvent::Exit = event {
            let st = handle.state::<AppComposition>();
            st.shutdown_desktop_services();
        }
    });
}
