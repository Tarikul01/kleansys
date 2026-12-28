mod apps;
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

/// Web view defaults that suit a small, mostly static interface. Variables the
/// user has already set win.
fn tune_web_view() {
    for (name, value) in [
        // This flat UI gains nothing from GPU compositing. It more than doubles
        // memory use and causes blank windows on some NVIDIA drivers.
        ("WEBKIT_DISABLE_COMPOSITING_MODE", "1"),
        // Compiling the little JavaScript there is costs about 20 MB and saves no
        // measurable CPU time.
        ("JSC_useJIT", "0"),
    ] {
        if std::env::var_os(name).is_none() {
            std::env::set_var(name, value);
        }
    }
}

/// Keep the backend small: it mostly waits, so one thread and one malloc arena
/// per CPU core would only hold memory.
fn limit_threads() {
    // SAFETY: mallopt only changes allocator settings; no other thread runs yet.
    #[cfg(target_env = "gnu")]
    unsafe {
        nix::libc::mallopt(nix::libc::M_ARENA_MAX, 2);
    }
    if let Ok(runtime) = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
    {
        tauri::async_runtime::set(runtime.handle().clone());
        // The runtime must live as long as the app.
        std::mem::forget(runtime);
    }
}

/// Give memory freed by a large scan back to the system.
pub fn release_memory() {
    // SAFETY: malloc_trim is thread-safe and only returns unused pages.
    #[cfg(target_env = "gnu")]
    unsafe {
        nix::libc::malloc_trim(0);
    }
}

pub fn run() {
    tune_web_view();
    limit_threads();
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(monitor::MonitorState::default())
        .manage(services::ProcessState::default())
        .manage(cleaner::CleanerState::default())
        .manage(apps::AppsState::default())
        .manage(duplicates::DuplicateState::default())
        .invoke_handler(tauri::generate_handler![
            monitor::system_info,
            monitor::metrics,
            cleaner::scan_items,
            cleaner::clean_items,
            cleaner::close_blocking_program,
            apps::app_summary,
            apps::list_apps,
            apps::app_usage,
            apps::plan_uninstall,
            apps::uninstall_app,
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
