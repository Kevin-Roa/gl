//! Spawning and supervising a game process tree.
//! Windows: the child is assigned to a Job Object. Unix: the child leads a new process group.

use std::{
    collections::BTreeMap,
    io,
    path::PathBuf,
    process::{Child, Command},
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SpawnSpec {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub env: BTreeMap<String, String>,
}

pub fn spawn_game(spec: &SpawnSpec) -> io::Result<GameProcess> {
    let mut cmd = Command::new(&spec.program);
    cmd.args(&spec.args).envs(&spec.env);
    if let Some(cwd) = &spec.cwd {
        cmd.current_dir(cwd);
    } else if let Some(parent) = spec.program.parent().filter(|p| p.is_dir()) {
        cmd.current_dir(parent);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let child = cmd.spawn()?;
    GameProcess::new(child)
}

pub struct GameProcess {
    child: Child,
    exit: Option<i32>,
    #[cfg(windows)]
    job: win::Job,
}

const POLL: Duration = Duration::from_millis(25);

impl GameProcess {
    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Exit code of the leader process once it has exited (-1 if killed by a signal).
    pub fn exit_code(&mut self) -> Option<i32> {
        self.reap();
        self.exit
    }

    fn reap(&mut self) {
        if self.exit.is_none()
            && let Ok(Some(st)) = self.child.try_wait()
        {
            self.exit = Some(st.code().unwrap_or(-1));
        }
    }

    /// True while the leader or any process in its tree is alive.
    pub fn is_running(&mut self) -> bool {
        self.reap();
        self.tree_alive()
    }

    /// Wait until the whole tree is gone. `Some(code)` on exit, `None` on timeout.
    pub fn wait_timeout(&mut self, timeout: Duration) -> io::Result<Option<i32>> {
        let end = Instant::now() + timeout;
        loop {
            if !self.is_running() {
                return Ok(Some(self.exit.unwrap_or(-1)));
            }
            if Instant::now() >= end {
                return Ok(None);
            }
            std::thread::sleep(POLL);
        }
    }
}

#[cfg(windows)]
impl GameProcess {
    fn new(child: Child) -> io::Result<Self> {
        let job = win::Job::new()?;
        if let Err(e) = job.assign(&child) {
            let mut child = child;
            let _ = child.kill();
            return Err(e);
        }
        Ok(Self {
            child,
            exit: None,
            job,
        })
    }

    fn tree_alive(&mut self) -> bool {
        match self.job.active_processes() {
            Some(n) => n > 0,
            None => self.exit.is_none(),
        }
    }

    /// Ask windows owned by the tree to close (WM_CLOSE). Returns whether any window was asked.
    pub fn request_close(&mut self) -> io::Result<bool> {
        Ok(self.job.post_close() > 0)
    }

    /// Terminate every process in the tree.
    pub fn kill_tree(&mut self) -> io::Result<()> {
        self.job.terminate()
    }
}

#[cfg(unix)]
impl GameProcess {
    fn new(child: Child) -> io::Result<Self> {
        Ok(Self { child, exit: None })
    }

    fn pgid(&self) -> libc::pid_t {
        self.child.id() as libc::pid_t
    }

    fn signal_group(&self, sig: libc::c_int) -> io::Result<bool> {
        // SAFETY: plain syscall; negative pid targets the process group.
        if unsafe { libc::kill(-self.pgid(), sig) } == 0 {
            return Ok(true);
        }
        let e = io::Error::last_os_error();
        if e.raw_os_error() == Some(libc::ESRCH) {
            Ok(false)
        } else {
            Err(e)
        }
    }

    fn tree_alive(&mut self) -> bool {
        // Leader may be gone while descendants keep the group alive.
        self.exit.is_none() || self.signal_group(0).unwrap_or(true)
    }

    /// SIGTERM to the whole group. Returns whether anything was signalled.
    pub fn request_close(&mut self) -> io::Result<bool> {
        self.signal_group(libc::SIGTERM)
    }

    /// SIGKILL to the whole group.
    pub fn kill_tree(&mut self) -> io::Result<()> {
        self.signal_group(libc::SIGKILL)?;
        let _ = self.child.wait();
        self.reap();
        Ok(())
    }
}

#[cfg(windows)]
mod win {
    use std::{io, os::windows::io::AsRawHandle, process::Child, ptr};
    use windows_sys::Win32::{
        Foundation::{CloseHandle, HANDLE, LPARAM, WPARAM},
        System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
            JOBOBJECT_BASIC_PROCESS_ID_LIST, JobObjectBasicAccountingInformation,
            JobObjectBasicProcessIdList, QueryInformationJobObject, TerminateJobObject,
        },
        UI::WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId, PostMessageW, WM_CLOSE},
    };

    pub struct Job(HANDLE);
    // SAFETY: job handles are usable from any thread.
    unsafe impl Send for Job {}
    unsafe impl Sync for Job {}

    impl Job {
        pub fn new() -> io::Result<Self> {
            let h = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
            if h.is_null() {
                Err(io::Error::last_os_error())
            } else {
                Ok(Self(h))
            }
        }

        pub fn assign(&self, child: &Child) -> io::Result<()> {
            if unsafe { AssignProcessToJobObject(self.0, child.as_raw_handle() as HANDLE) } == 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(())
            }
        }

        pub fn terminate(&self) -> io::Result<()> {
            if unsafe { TerminateJobObject(self.0, 1) } == 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(())
            }
        }

        pub fn active_processes(&self) -> Option<u32> {
            let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = unsafe { std::mem::zeroed() };
            let ok = unsafe {
                QueryInformationJobObject(
                    self.0,
                    JobObjectBasicAccountingInformation,
                    &mut info as *mut _ as *mut _,
                    size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                    ptr::null_mut(),
                )
            };
            (ok != 0).then_some(info.ActiveProcesses)
        }

        fn pids(&self) -> Vec<u32> {
            // u64 backing keeps the buffer aligned for the struct.
            let mut buf = vec![0u64; 258];
            let ok = unsafe {
                QueryInformationJobObject(
                    self.0,
                    JobObjectBasicProcessIdList,
                    buf.as_mut_ptr() as *mut _,
                    (buf.len() * 8) as u32,
                    ptr::null_mut(),
                )
            };
            if ok == 0 {
                return Vec::new();
            }
            let list = buf.as_ptr() as *const JOBOBJECT_BASIC_PROCESS_ID_LIST;
            unsafe {
                let n = (*list).NumberOfProcessIdsInList as usize;
                let first = ptr::addr_of!((*list).ProcessIdList) as *const usize;
                (0..n.min(256)).map(|i| *first.add(i) as u32).collect()
            }
        }

        /// Post WM_CLOSE to top-level windows of tree members; returns how many were posted.
        pub fn post_close(&self) -> usize {
            struct Ctx {
                pids: Vec<u32>,
                posted: usize,
            }
            unsafe extern "system" fn cb(hwnd: HANDLE, lparam: LPARAM) -> i32 {
                let ctx = unsafe { &mut *(lparam as *mut Ctx) };
                let mut pid = 0u32;
                unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
                if ctx.pids.contains(&pid)
                    && unsafe { PostMessageW(hwnd, WM_CLOSE, 0 as WPARAM, 0) } != 0
                {
                    ctx.posted += 1;
                }
                1
            }
            let mut ctx = Ctx {
                pids: self.pids(),
                posted: 0,
            };
            if ctx.pids.is_empty() {
                return 0;
            }
            unsafe { EnumWindows(Some(cb), &mut ctx as *mut Ctx as LPARAM) };
            ctx.posted
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.0) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sleeper() -> SpawnSpec {
        #[cfg(windows)]
        let (p, a) = ("ping", vec!["-n", "60", "127.0.0.1"]);
        #[cfg(unix)]
        let (p, a) = ("sleep", vec!["60"]);
        SpawnSpec {
            program: p.into(),
            args: a.into_iter().map(String::from).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn exit_code_is_reported() {
        #[cfg(windows)]
        let (p, a) = ("cmd", vec!["/c", "exit 3"]);
        #[cfg(unix)]
        let (p, a) = ("sh", vec!["-c", "exit 3"]);
        let spec = SpawnSpec {
            program: p.into(),
            args: a.into_iter().map(String::from).collect(),
            ..Default::default()
        };
        let mut g = spawn_game(&spec).unwrap();
        assert_eq!(g.wait_timeout(Duration::from_secs(10)).unwrap(), Some(3));
        assert!(!g.is_running());
        assert_eq!(g.exit_code(), Some(3));
    }

    #[test]
    fn kill_tree_stops_process() {
        let mut g = spawn_game(&sleeper()).unwrap();
        assert!(g.is_running());
        assert_eq!(g.wait_timeout(Duration::from_millis(100)).unwrap(), None);
        g.kill_tree().unwrap();
        assert!(g.wait_timeout(Duration::from_secs(10)).unwrap().is_some());
        assert!(!g.is_running());
    }

    #[cfg(windows)]
    #[test]
    fn kills_grandchildren() {
        // cmd spawns ping as a child; killing the job must take both.
        let spec = SpawnSpec {
            program: "cmd".into(),
            args: vec!["/c".into(), "ping -n 60 127.0.0.1 >nul".into()],
            ..Default::default()
        };
        let mut g = spawn_game(&spec).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        assert!(g.is_running());
        g.kill_tree().unwrap();
        assert!(g.wait_timeout(Duration::from_secs(10)).unwrap().is_some());
    }

    #[cfg(unix)]
    #[test]
    fn term_closes() {
        let mut g = spawn_game(&sleeper()).unwrap();
        assert!(g.request_close().unwrap());
        assert!(g.wait_timeout(Duration::from_secs(10)).unwrap().is_some());
    }
}
