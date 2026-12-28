//! Root side of KleanSys. Reads a JSON array of actions on stdin, validates and
//! runs each one, and reports a result line per action on stdout.

use kleansys_helper::{plan, sysfiles, ActionResult, PrivAction, Step, RESULT_PREFIX};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

const MAX_REQUEST: u64 = 16 * 1024 * 1024;

fn main() -> ExitCode {
    if !nix::unistd::geteuid().is_root() {
        eprintln!("kleansys-helper must be started through pkexec");
        return ExitCode::from(2);
    }
    let mut input = String::new();
    if let Err(e) = std::io::stdin().take(MAX_REQUEST).read_to_string(&mut input) {
        eprintln!("cannot read request: {e}");
        return ExitCode::from(2);
    }
    let actions: Vec<PrivAction> = match serde_json::from_str(&input) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("rejected malformed request: {e}");
            return ExitCode::from(2);
        }
    };

    let mut all_ok = true;
    for (index, action) in actions.iter().enumerate() {
        let outcome = plan(action).and_then(|steps| steps.iter().try_for_each(run));
        all_ok &= outcome.is_ok();
        let result = ActionResult {
            index,
            ok: outcome.is_ok(),
            message: outcome.err().unwrap_or_default(),
        };
        if let Ok(json) = serde_json::to_string(&result) {
            println!("{RESULT_PREFIX}{json}");
            let _ = std::io::stdout().flush();
        }
    }
    if all_ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn run(step: &Step) -> Result<(), String> {
    match step {
        Step::Exec { program, args } => {
            println!("$ {program} {}", args.join(" "));
            let status = Command::new(program)
                .args(args)
                .env_clear()
                .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin:/snap/bin")
                .env("LC_ALL", "C")
                .env("HOME", "/root")
                .env("DEBIAN_FRONTEND", "noninteractive")
                .current_dir("/")
                .stdin(Stdio::null())
                .status()
                .map_err(|e| format!("cannot run {program}: {e}"))?;
            if status.success() {
                Ok(())
            } else {
                Err(format!("{program} exited with {status}"))
            }
        }
        Step::Unlink(paths) => each(paths, "removed", sysfiles::unlink),
        Step::Empty(paths) => each(paths, "emptied", sysfiles::empty),
    }
}

fn each(paths: &[PathBuf], done: &str, act: fn(&Path) -> Result<(), String>) -> Result<(), String> {
    let mut failed = Vec::new();
    for path in paths {
        match act(path) {
            Ok(()) => println!("{done} {}", path.display()),
            Err(e) => {
                eprintln!("{e}");
                failed.push(e);
            }
        }
    }
    match failed.first() {
        None => Ok(()),
        Some(first) => Err(format!(
            "{} of {} files not {done} ({first})",
            failed.len(),
            paths.len()
        )),
    }
}
