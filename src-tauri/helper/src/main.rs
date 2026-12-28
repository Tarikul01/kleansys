//! Root side of KleanSys on Linux. Reads a JSON array of actions on stdin,
//! validates and runs each one, and reports a result line per action on stdout.
//! On Windows the app itself does this when it is started with administrator
//! rights, so there is nothing here.

#[cfg(unix)]
mod root;

fn main() -> std::process::ExitCode {
    #[cfg(unix)]
    return root::main();
    #[cfg(windows)]
    std::process::ExitCode::from(2)
}
