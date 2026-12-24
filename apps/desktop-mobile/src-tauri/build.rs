//! Generates the Tauri context for the app, with the list of its commands.
//!
//! Listing the commands makes Tauri check every call from a window against the capabilities in
//! `capabilities/`: each window may call only the commands its own file allows (`allow-<command>`), so a page
//! that is not the main window cannot export, import or change keys.

/// Every command the app registers (`generate_handler!` in `src/lib.rs`).
const COMMANDS: &[&str] = &[
    "panel_state",
    "main_state",
    "edit_entry",
    "update_entry",
    "copy_code",
    "next_hotp",
    "unlock",
    "retry_open",
    "restore_previous",
    "open_main",
    "open_gate",
    "stage_text",
    "stage_file",
    "stage_manual",
    "staged_view",
    "commit_import",
    "cancel_import",
    "set_pinned",
    "set_tags",
    "move_entry",
    "trash_entry",
    "restore_entry",
    "purge_entry",
    "trash_list",
    "entry_history",
    "batch_entries",
    "key_info",
    "preview_key",
    "replace_key",
    "rename_entry",
    "set_shortcut",
    "get_settings",
    "set_settings",
    "set_search_panel_shortcut",
    "type_code",
    "typing_status",
    "ask_typing_permission",
    "export_file",
    "export_google",
    "entry_qr",
    "sync_state",
    "open_sync_window",
    "open_pair_window",
    "pair_invite",
    "search_windows",
    "join_sync",
    "join_pair",
    "answer_ask",
    "close_session",
    "rename_device",
    "remove_device",
    "leave_group",
    "hide_panel",
];

fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let manifest = tauri_build::AppManifest::new().commands(COMMANDS);
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(manifest))?;
    Ok(())
}
