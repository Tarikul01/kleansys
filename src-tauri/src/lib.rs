mod cleaner;
mod devcache;
mod docker;
mod duplicates;
mod fsutil;
mod monitor;
mod privileged;
mod runner;
mod safety;
mod services;

/// Paint without GPU compositing unless the user has set a preference. This flat
/// UI gains nothing from it, it more than doubles memory use, and it is what
/// causes blank WebKitGTK windows on some NVIDIA drivers.
fn disable_compositing() {
    const VAR: &str = "WEBKIT_DISABLE_COMPOSITING_MODE";
    if std::env::var_os(VAR).is_none() {
        std::env::set_var(VAR, "1");
    }
}

pub fn run() {
    disable_compositing();
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(monitor::MonitorState::default())
        .manage(services::ProcessState::default())
        .manage(cleaner::CleanerState::default())
        .manage(duplicates::DuplicateState::default())
        .invoke_handler(tauri::generate_handler![
            monitor::system_info,
            monitor::metrics,
            cleaner::scan_items,
            cleaner::clean_items,
            docker::docker_overview,
            docker::docker_remove_containers,
            docker::docker_remove_images,
            docker::docker_remove_volumes,
            docker::docker_prune_networks,
            docker::docker_prune_build_cache,
            services::list_processes,
            services::signal_process,
            services::list_services,
            services::control_service,
            services::list_autostart,
            services::set_autostart,
            duplicates::default_scan_dirs,
            duplicates::find_duplicates,
            duplicates::cancel_duplicate_scan,
            duplicates::trash_files,
        ])
        .run(tauri::generate_context!())
        .expect("failed to start KleanSys");
}
