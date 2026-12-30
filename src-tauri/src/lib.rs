#[cfg_attr(windows, path = "windows/apps.rs")]
mod apps;
mod cleaner;
mod devcache;
mod docker;
mod duplicates;
mod fsutil;
mod monitor;
mod ports;
#[cfg_attr(windows, path = "windows/privileged.rs")]
mod privileged;
mod processes;
mod runner;
mod safety;
#[cfg_attr(windows, path = "windows/scan.rs")]
mod scan;
#[cfg_attr(windows, path = "windows/services.rs")]
mod services;
#[cfg(windows)]
#[path = "windows/tools.rs"]
mod tools;

/// Web view defaults that suit a small, mostly static interface. Variables the
/// user has already set win.
#[cfg(unix)]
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
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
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
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    unsafe {
        nix::libc::malloc_trim(0);
    }
}

/// Which system the interface should speak about.
#[tauri::command]
fn platform() -> &'static str {
    std::env::consts::OS
}

/// Windows starts this program a second time, as administrator, to carry out
/// what the user confirmed. Returns the exit code in that case.
pub fn elevated() -> Option<i32> {
    #[cfg(windows)]
    {
        let args: Vec<String> = std::env::args().skip(1).collect();
        if let [flag, pipe] = args.as_slice() {
            if flag == privileged::ELEVATED_FLAG {
                return Some(privileged::serve(pipe));
            }
        }
    }
    None
}

pub fn run() {
    #[cfg(unix)]
    tune_web_view();
    limit_threads();
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(monitor::MonitorState::default())
        .manage(processes::ProcessState::default())
        .manage(cleaner::CleanerState::default())
        .manage(apps::AppsState::default())
        .manage(duplicates::DuplicateState::default())
        .invoke_handler(tauri::generate_handler![
            platform,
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
            docker::docker_remove_apps,
            docker::docker_remove_images,
            docker::docker_remove_volumes,
            docker::docker_prune_networks,
            docker::docker_prune_build_cache,
            processes::list_processes,
            processes::signal_process,
            ports::list_ports,
            ports::stop_port,
            services::list_services,
            services::control_service,
            services::list_autostart,
            services::set_autostart,
            duplicates::default_scan_dirs,
            duplicates::find_duplicates,
            duplicates::cancel_duplicate_scan,
            duplicates::trash_files,
            #[cfg(windows)]
            tools::performance,
            #[cfg(windows)]
            tools::set_power_plan,
            #[cfg(windows)]
            tools::set_effect,
            #[cfg(windows)]
            tools::flush_dns,
            #[cfg(windows)]
            tools::run_tool,
            #[cfg(windows)]
            tools::open_settings,
        ])
        .run(tauri::generate_context!())
        .expect("failed to start KleanSys");
}
