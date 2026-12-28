//! Read-only command execution with a fixed locale and a hard timeout.

use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub struct Output {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

/// Variables an AppImage injects that would make system tools load its libraries.
const LEAKY_ENV: &[&str] = &[
    "LD_LIBRARY_PATH",
    "LD_PRELOAD",
    "GIO_MODULE_DIR",
    "GTK_PATH",
    "GTK_EXE_PREFIX",
    "PYTHONHOME",
    "PYTHONPATH",
    "PERLLIB",
];

pub fn clean_env(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Console programs would otherwise flash a window.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.env("LC_ALL", "C").env("LANGUAGE", "C");
    if std::env::var_os("APPDIR").is_some() {
        for var in LEAKY_ENV {
            cmd.env_remove(var);
        }
    }
}

/// Run a query command to completion. Stdin is closed, so nothing can prompt.
pub fn run<S: AsRef<std::ffi::OsStr>>(program: &str, args: &[S], timeout: Duration) -> Result<Output, String> {
    let mut cmd = Command::new(program);
    clean_env(&mut cmd);
    let mut child = cmd
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run {program}: {e}"))?;

    fn drain(mut r: impl Read + Send + 'static) -> std::thread::JoinHandle<String> {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = r.read_to_end(&mut buf);
            String::from_utf8_lossy(&buf).into_owned()
        })
    }
    let out = drain(child.stdout.take().ok_or("no stdout")?);
    let err = drain(child.stderr.take().ok_or("no stderr")?);

    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        if started.elapsed() > timeout {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("{program} did not answer within {} s", timeout.as_secs()));
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    Ok(Output {
        success: status.success(),
        stdout: out.join().unwrap_or_default(),
        stderr: err.join().unwrap_or_default(),
    })
}

/// Like [`run`], but a non-zero exit becomes an error carrying stderr.
pub fn text<S: AsRef<std::ffi::OsStr>>(program: &str, args: &[S]) -> Result<String, String> {
    let out = run(program, args, Duration::from_secs(60))?;
    if out.success {
        Ok(out.stdout)
    } else {
        let detail = out.stderr.trim();
        Err(if detail.is_empty() {
            format!("{program} failed")
        } else {
            detail.to_string()
        })
    }
}
