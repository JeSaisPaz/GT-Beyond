//! Every compiler and linker the build starts, so none outlives it. No new process group or
//! session: the launcher ends a builder by ending its group.

use std::io::{self, Read};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Mutex, PoisonError};

static RUNNING: Mutex<Vec<Child>> = Mutex::new(Vec::new());

fn running() -> std::sync::MutexGuard<'static, Vec<Child>> {
    RUNNING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Run `command` to its end: its status and what it wrote to stderr.
pub fn run(mut command: Command) -> io::Result<(ExitStatus, String)> {
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    let (id, stderr) = {
        // Started under the lock, so `abort` cannot miss it.
        let mut running = running();
        let mut child = command.spawn()?;
        let found = (child.id(), child.stderr.take());
        running.push(child);
        found
    };
    let mut text = Vec::new();
    let read = stderr.map_or(Ok(0), |mut pipe| pipe.read_to_end(&mut text));
    let mut child = {
        let mut running = running();
        let at = running.iter().position(|c| c.id() == id).expect("only this thread removes it");
        running.swap_remove(at)
    };
    let status = child.wait()?;
    read?;
    Ok((status, String::from_utf8_lossy(&text).into_owned()))
}

/// The launcher is gone or wants us gone: end every child, then this process.
pub fn abort() -> ! {
    // Held to the end, so nothing new starts.
    let mut running = running();
    // As the leader of its own group (the launcher starts it so), everything started is in it.
    #[cfg(unix)]
    // SAFETY: plain system calls. 0 is this process's own group, ended only when we lead it. That says who made the
    // group, not who is in it: a shell's pipeline that begins with us ends with us.
    unsafe {
        if libc::getpgrp() == libc::getpid() {
            libc::kill(0, libc::SIGKILL);
        }
    }
    for child in running.iter_mut() {
        let _ = child.kill();
    }
    std::process::exit(1);
}
