//! The process that started this one. A tool can go without ending what it
//! left in the background, and nobody reads what that prints.
use rustix::process::{Pid, getpgrp, getpid, getppid, getsid, test_kill_process};
use std::io;
use std::sync::OnceLock;

static CALLER: OnceLock<Option<Pid>> = OnceLock::new();

/// Who started this process. The first call is the program's first act: a
/// shell that only left it in the background is soon gone.
pub(super) fn caller() -> Option<Pid> {
    *CALLER.get_or_init(getppid)
}

/// Whether the shell was gone even before this process could look. Its group
/// still has that shell's ID, and its parent now is of another session. A
/// pipeline's first command can go too, but there the shell is the parent.
fn orphaned() -> bool {
    let group = getpgrp();
    group != getpid()
        && test_kill_process(group) == Err(rustix::io::Errno::SRCH)
        && getsid(caller()).ok() != getsid(None).ok()
}

/// Refuse to go on once the process that started this one has gone.
pub(super) fn tended() -> io::Result<()> {
    if getppid() == caller() && !orphaned() {
        return Ok(());
    }
    Err(io::Error::other(
        "the command that started this one has ended, so nobody would read what it prints. If \
         your tool doesn't tell you when a background command ends, run substate watch --now \
         before you edit and before you push instead",
    ))
}
