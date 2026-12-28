//! Bridges the GUI to root through pkexec.
//!
//! With the .deb installed, one Polkit prompt starts the validated helper for a
//! whole batch. Without it (AppImage, development) each action is planned here
//! and its system binary is run directly by pkexec.

use crate::runner::{self, Stream};
use kleansys_helper::{plan, ActionResult, PrivAction, Step, HELPER_PATH, RESULT_PREFIX};
use std::os::unix::fs::MetadataExt;
use tauri::AppHandle;

const PKEXEC: &str = "/usr/bin/pkexec";
const RM: &str = "/usr/bin/rm";
const TRUNCATE: &str = "/usr/bin/truncate";

fn helper_installed() -> bool {
    std::fs::symlink_metadata(HELPER_PATH).is_ok_and(|m| m.is_file() && m.uid() == 0 && m.mode() & 0o022 == 0)
}

/// Run actions as root; one result per action, in order. A number is what the
/// elevated side measured as freed.
pub async fn run(app: &AppHandle, actions: Vec<PrivAction>) -> Vec<Result<Option<u64>, String>> {
    if actions.is_empty() {
        return vec![];
    }
    let results = if helper_installed() {
        run_helper(app, &actions).await
    } else {
        run_direct(app, actions).await
    };
    results.into_iter().map(|r| r.map(|()| None)).collect()
}

async fn run_helper(app: &AppHandle, actions: &[PrivAction]) -> Vec<Result<(), String>> {
    let request = match serde_json::to_string(actions) {
        Ok(r) => r,
        Err(e) => return vec![Err(e.to_string()); actions.len()],
    };
    let done = match runner::stream(app, PKEXEC, &[HELPER_PATH.to_string()], Some(request)).await {
        Ok(d) => d,
        Err(e) => return vec![Err(e); actions.len()],
    };
    let missing = pkexec_error(done.code).unwrap_or_else(|| done.error());
    let mut results = vec![Err(missing); actions.len()];
    for line in done.stdout.iter().filter_map(|l| l.strip_prefix(RESULT_PREFIX)) {
        if let Ok(r) = serde_json::from_str::<ActionResult>(line) {
            if let Some(slot) = results.get_mut(r.index) {
                *slot = if r.ok { Ok(()) } else { Err(r.message) };
            }
        }
    }
    results
}

async fn run_direct(app: &AppHandle, actions: Vec<PrivAction>) -> Vec<Result<(), String>> {
    let mut results: Vec<Result<(), String>> = Vec::with_capacity(actions.len());
    let mut dismissed = false;
    for action in actions {
        if dismissed {
            // Do not nag with more password prompts after the user said no.
            results.push(Err("skipped: authorization was cancelled".into()));
            continue;
        }
        let result = run_direct_one(app, action).await;
        dismissed = matches!(&result, Err(e) if Some(e) == pkexec_error(Some(126)).as_ref());
        results.push(result);
    }
    results
}

async fn run_direct_one(app: &AppHandle, action: PrivAction) -> Result<(), String> {
    let steps = tauri::async_runtime::spawn_blocking(move || plan(&action))
        .await
        .map_err(|e| e.to_string())??;
    for step in steps {
        let commands: Vec<Vec<String>> = match step {
            Step::Exec { program, args } => vec![std::iter::once(program.to_string()).chain(args).collect()],
            Step::Empty(paths) => {
                let mut cmd = [TRUNCATE, "--no-create", "--size=0", "--"].map(String::from).to_vec();
                cmd.extend(paths.iter().map(|p| p.to_string_lossy().into_owned()));
                vec![cmd]
            }
            Step::Unlink(paths) => {
                let mut cmd = vec![RM.to_string(), "-f".into(), "--".into()];
                cmd.extend(paths.iter().map(|p| p.to_string_lossy().into_owned()));
                if cmd.iter().map(|a| a.len() + 9).sum::<usize>() > 1_500_000 {
                    return Err("too many files for one command; install the .deb package instead".into());
                }
                vec![cmd]
            }
        };
        for cmd in commands {
            let done = runner::stream(app, PKEXEC, &cmd, None).await?;
            if !done.success() {
                return Err(pkexec_error(done.code).unwrap_or_else(|| done.error()));
            }
        }
    }
    runner::log(app, Stream::Info, "done");
    Ok(())
}

fn pkexec_error(code: Option<i32>) -> Option<String> {
    match code {
        Some(126) => Some("authorization was cancelled".into()),
        Some(127) => Some("not authorized, or no Polkit agent is running".into()),
        _ => None,
    }
}
