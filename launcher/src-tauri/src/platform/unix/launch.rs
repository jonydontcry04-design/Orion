//! The worker owns the child until its entire process group is quiescent.
//! Leave an exited leader waitable so its PID cannot be recycled during Stop.
use crate::platform::SYSTEM;
use anyhow::{Context, Result, ensure};
use rustix::process::{
    Pid, Signal, WaitId, WaitIdOptions, getpgid, getpgrp, kill_process_group, waitid,
};
use std::{
    process::{Child, Command, ExitStatus},
    time::{Duration, Instant},
};

pub(crate) struct RunningChild {
    pub(crate) child: Child,
    group: Pid,
    stopping: Option<Instant>,
    killed: bool,
}
impl RunningChild {
    pub(crate) fn spawn(
        cmd: Command,
        installation: &mut crate::instance::Installation,
    ) -> Result<Self> {
        let mut child = installation
            .spawn(crate::platform::seal(cmd)?)
            .with_context(|| format!("Starting the {SYSTEM} runner"))?;
        let group = Pid::from_child(&child);
        if child.id() <= 1 || group == getpgrp() || getpgid(Some(group)) != Ok(group) {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("Could not verify a private runner process group");
        }
        Ok(Self {
            child,
            group,
            stopping: None,
            killed: false,
        })
    }

    fn signal(&self, signal: Signal) -> Result<()> {
        match kill_process_group(self.group, signal) {
            Ok(()) | Err(rustix::io::Errno::SRCH) => Ok(()),
            Err(e) => Err(e).with_context(|| format!("Signalling the {SYSTEM} runner group")),
        }
    }

    pub(crate) fn poll(&mut self, cancel: bool) -> Result<Option<ExitStatus>> {
        if cancel && self.stopping.is_none() {
            self.signal(Signal::TERM)?;
            self.stopping = Some(Instant::now());
        }
        if let Some(start) = self.stopping {
            if !self.killed && start.elapsed() >= Duration::from_millis(900) {
                self.signal(Signal::KILL)?;
                self.killed = true;
            }
            ensure!(
                start.elapsed() < Duration::from_secs(8),
                "Runner group did not stop after SIGKILL"
            );
        }
        let options = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
        if waitid(WaitId::Pid(self.group), options)?.is_none() || live_group(self.child.id(), true)?
        {
            return Ok(None);
        }
        Ok(Some(self.child.wait()?))
    }
}

#[cfg(target_os = "linux")]
pub(super) fn live_group(group_id: u32, skip_leader: bool) -> Result<bool> {
    // A signal-0 check would also include our zombie leader. Do not treat
    // zombies waiting for an external reaper as running processes.
    for entry in std::fs::read_dir("/proc")? {
        let entry = entry?;
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|s| s.parse::<u32>().ok())
        else {
            continue;
        };
        if skip_leader && pid == group_id {
            continue;
        }
        // A process name may include ')' or arbitrary non-UTF8 bytes.
        let stat = match std::fs::read(entry.path().join("stat")) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                // Restricted procfs. A group member we cannot inspect is not proof of completion.
                if pid > 1
                    && Pid::from_raw(pid as i32).is_some_and(|p| {
                        getpgid(Some(p)).is_ok_and(|g| g.as_raw_pid() as u32 == group_id)
                    })
                {
                    return Err(e.into());
                }
                continue;
            }
            Err(e) => return Err(e.into()),
        };
        let fields = stat
            .rsplit(|b| *b == b')')
            .next()
            .context("Invalid process status")?;
        let mut fields = std::str::from_utf8(fields)?.split_whitespace();
        let state = fields.next();
        let group = fields.nth(1).and_then(|s| s.parse::<u32>().ok());
        if group == Some(group_id) && !matches!(state, Some("Z" | "X")) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// A zombie has exited and only waits for its parent, so it does not count.
#[cfg(target_os = "macos")]
pub(super) fn live_group(group_id: u32, skip_leader: bool) -> Result<bool> {
    let mut pids = vec![0i32; 256];
    let count = loop {
        let size = i32::try_from(pids.len() * size_of::<i32>())?;
        // SAFETY: a buffer of the size given.
        let count =
            unsafe { libc::proc_listpgrppids(group_id as i32, pids.as_mut_ptr().cast(), size) };
        ensure!(
            count >= 0,
            "Listing the runner group: {}",
            std::io::Error::last_os_error()
        );
        if (count as usize) < pids.len() {
            break count as usize;
        }
        pids.resize(pids.len() * 2, 0);
    };
    for &pid in &pids[..count] {
        if pid <= 0 || (skip_leader && pid as u32 == group_id) {
            continue;
        }
        let size = size_of::<libc::proc_bsdinfo>() as i32;
        // SAFETY: a plain C structure, filled up to the size given.
        let (read, info) = unsafe {
            let mut info: libc::proc_bsdinfo = std::mem::zeroed();
            let read =
                libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), size);
            (read, info)
        };
        if read != size {
            // It ended after the list was made, or it is a zombie, which has no
            // such record. Anything else is not proof that the group is done.
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() == Some(libc::ESRCH) {
                continue;
            }
            return Err(error).context("Checking a process of the runner group");
        }
        if info.pbi_pgid == group_id && info.pbi_status != libc::SZOMB {
            return Ok(true);
        }
    }
    Ok(false)
}

#[test]
fn stop_after_leader_exit_escalates_without_touching_another_group() {
    use std::{process::Stdio, thread::sleep};
    let tmp = tempfile::tempdir().unwrap();
    let mut cmd = Command::new("/bin/bash");
    cmd.current_dir(tmp.path()).args(["-c",r#"(trap '' TERM; echo ready > alive; exec /bin/sleep 30) & while ! test -f alive; do :; done"#]).stdout(Stdio::null());
    let mut installation =
        crate::instance::lock_install_pair(tmp.path(), &tmp.path().join("app")).unwrap();
    let mut running = RunningChild::spawn(cmd, &mut installation).unwrap();
    let mut other = Command::new("/bin/sleep").arg("5").spawn().unwrap();
    let start = Instant::now();
    while !tmp.path().join("alive").exists() {
        assert!(start.elapsed() < Duration::from_secs(2));
        sleep(Duration::from_millis(10));
    }
    sleep(Duration::from_millis(40));
    assert!(running.poll(false).unwrap().is_none());
    while running.poll(true).unwrap().is_none() {
        sleep(Duration::from_millis(20));
    }
    assert!(running.killed);
    assert!(other.try_wait().unwrap().is_none());
    other.kill().unwrap();
    other.wait().unwrap();
}

/// The guest's window belongs to the wrapper. The runner goes by the game's
/// first log lines instead.
pub(crate) fn has_game_window(_: u32) -> bool {
    false
}
