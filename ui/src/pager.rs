//! Show text in the user's pager (`$PAGER`, else `less`): page source.
//!
//! The pager gets the terminal for as long as it runs: the UI leaves raw mode
//! and the alternate screen, the input thread stops reading (see `abi`), and
//! the pager runs as the terminal's foreground process group, so Ctrl+C or
//! Ctrl+Z there reach the pager and never the browser. The text goes in a
//! private temporary file that is removed when the pager exits.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

use crate::term::Term;

/// The pager command: `$PAGER` (may hold options, as `less -R`), else less.
pub fn command() -> String {
    std::env::var("PAGER").ok().filter(|p| !p.trim().is_empty()).unwrap_or_else(|| "less".into())
}

/// A new file name in $XDG_RUNTIME_DIR (the engine adapter makes sure one
/// exists), else the temporary directory.
fn temp_path(name: &str) -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    dir.join(format!("tetron-ladybird-{}-{n}-{name}", std::process::id()))
}

/// Run `$PAGER file` on the terminal and wait for it. The caller redraws.
pub fn show(term: &Term, name: &str, text: &str) -> Result<(), String> {
    let path = temp_path(name);
    let mut file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path).map_err(|e| format!("pager: {e}"))?;
    file.write_all(text.as_bytes()).map_err(|e| format!("pager: {e}"))?;
    drop(file);
    let result = run(term, &path);
    let _ = fs::remove_file(&path);
    result
}

fn run(term: &Term, path: &std::path::Path) -> Result<(), String> {
    let pager = command();
    let mut cmd = Command::new("/bin/sh");
    // The pager string is the user's own: the shell splits its options.
    cmd.arg("-c").arg(format!("exec {pager} \"$1\"")).arg("sh").arg(path);
    // stdout and stderr are a log file (see main.cpp): the pager writes to
    // the terminal instead. stdin is the terminal already.
    let out = term.writer();
    let err = out.try_clone().map_err(|e| format!("pager: {e}"))?;
    cmd.stdout(Stdio::from(out)).stderr(Stdio::from(err));
    // In the child, before exec: a process group of its own, made the
    // terminal's foreground group. SIGTTOU is ignored for that call, as a
    // background group may not otherwise set it.
    unsafe {
        cmd.pre_exec(|| {
            libc::setpgid(0, 0);
            let old = libc::signal(libc::SIGTTOU, libc::SIG_IGN);
            libc::tcsetpgrp(libc::STDIN_FILENO, libc::getpid());
            libc::signal(libc::SIGTTOU, old);
            Ok(())
        });
    }

    term.suspend();
    let status = match cmd.spawn() {
        Ok(child) => Ok(wait(child.id() as libc::pid_t)),
        Err(e) => Err(format!("pager {pager}: {e}")),
    };
    // The terminal's foreground group back to ours.
    unsafe {
        let old = libc::signal(libc::SIGTTOU, libc::SIG_IGN);
        libc::tcsetpgrp(libc::STDIN_FILENO, libc::getpgrp());
        libc::signal(libc::SIGTTOU, old);
    }
    let _ = term.resume();
    match status? {
        127 => Err(format!("pager not found: {pager} (set $PAGER)")),
        _ => Ok(()),
    }
}

/// Wait for the pager to exit; its exit code. A pager stopped by Ctrl+Z has
/// no shell to resume it, so it continues at once.
fn wait(pid: libc::pid_t) -> i32 {
    loop {
        let mut status = 0;
        let r = unsafe { libc::waitpid(pid, &mut status, libc::WUNTRACED) };
        if r < 0 {
            if std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            return -1;
        }
        if libc::WIFSTOPPED(status) {
            unsafe { libc::kill(pid, libc::SIGCONT) };
            continue;
        }
        if libc::WIFEXITED(status) {
            return libc::WEXITSTATUS(status);
        }
        return -1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temp_names_differ() {
        assert_ne!(temp_path("a.html"), temp_path("a.html"));
        assert!(temp_path("x.html").to_string_lossy().ends_with("-x.html"));
    }
}
