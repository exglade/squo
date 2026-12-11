//! One owned process tree. Windows starts suspended so no descendant can escape
//! before job assignment. Closing the job also covers loss of the scheduler host.
use std::io;
use std::process::{Child, Command, ExitStatus};

pub(super) struct ProcessTree {
    pub child: Child,
    scope: platform::Scope,
    stopped: bool,
}

impl ProcessTree {
    pub fn spawn(command: Command) -> io::Result<Self> {
        let (scope, child) = platform::Scope::spawn(command)?;
        Ok(Self {
            child,
            scope,
            stopped: false,
        })
    }

    pub fn has_exited(&mut self) -> io::Result<bool> {
        self.scope.has_exited(&mut self.child)
    }

    /// Stop descendants before joining pipe threads or releasing workspaces.
    pub fn stop(&mut self) -> io::Result<ExitStatus> {
        self.scope.terminate()?;
        let status = self.child.wait()?;
        self.stopped = true;
        Ok(status)
    }
}

impl Drop for ProcessTree {
    fn drop(&mut self) {
        if !self.stopped {
            let _ = self.stop();
        }
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::mem::{size_of, zeroed};
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::os::windows::process::CommandExt;
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD, THREADENTRY32,
    };
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectBasicAccountingInformation,
        JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
        TerminateJobObject, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    use windows_sys::Win32::System::Threading::{
        GetProcessIdOfThread, OpenThread, ResumeThread, CREATE_NO_WINDOW, CREATE_SUSPENDED,
        THREAD_QUERY_LIMITED_INFORMATION, THREAD_SUSPEND_RESUME,
    };

    pub struct Scope(OwnedHandle);

    fn owned(handle: HANDLE) -> io::Result<OwnedHandle> {
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            Err(io::Error::last_os_error())
        } else {
            // SAFETY: successful Win32 creation/open functions transfer ownership.
            Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
        }
    }

    impl Scope {
        pub fn spawn(mut command: Command) -> io::Result<(Self, Child)> {
            // SAFETY: null security/name uses a private non-inheritable job.
            let scope = Self(owned(unsafe {
                CreateJobObjectW(std::ptr::null(), std::ptr::null())
            })?);
            // SAFETY: these Win32 information structures are zero-initializable.
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let configured = unsafe {
                SetInformationJobObject(
                    scope.0.as_raw_handle(),
                    JobObjectExtendedLimitInformation,
                    (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                    size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                )
            };
            if configured == 0 {
                return Err(io::Error::last_os_error());
            }
            command.creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED);
            let mut child = command.spawn()?;
            let ready = (|| {
                // The primary thread is still suspended; no codec/child has run.
                if unsafe {
                    AssignProcessToJobObject(scope.0.as_raw_handle(), child.as_raw_handle())
                } == 0
                {
                    return Err(io::Error::last_os_error());
                }
                resume_worker_threads(child.id())
            })();
            if let Err(error) = ready {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
            Ok((scope, child))
        }

        pub fn has_exited(&self, child: &mut Child) -> io::Result<bool> {
            Ok(child.try_wait()?.is_some())
        }

        pub fn terminate(&self) -> io::Result<()> {
            if unsafe { TerminateJobObject(self.0.as_raw_handle(), 1) } == 0 {
                return Err(io::Error::last_os_error());
            }
            let started = Instant::now();
            loop {
                let mut accounting: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = unsafe { zeroed() };
                if unsafe {
                    QueryInformationJobObject(
                        self.0.as_raw_handle(),
                        JobObjectBasicAccountingInformation,
                        (&mut accounting as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(),
                        size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                        std::ptr::null_mut(),
                    )
                } == 0
                {
                    return Err(io::Error::last_os_error());
                }
                if accounting.ActiveProcesses == 0 {
                    return Ok(());
                }
                if started.elapsed() >= Duration::from_secs(5) {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "Worker process tree did not terminate",
                    ));
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    fn resume_worker_threads(process_id: u32) -> io::Result<()> {
        let snapshot = owned(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) })?;
        let mut entry: THREADENTRY32 = unsafe { zeroed() };
        entry.dwSize = size_of::<THREADENTRY32>() as u32;
        let mut found = unsafe { Thread32First(snapshot.as_raw_handle(), &mut entry) };
        let mut resumed = false;
        while found != 0 {
            if entry.th32OwnerProcessID == process_id {
                let thread = owned(unsafe {
                    OpenThread(
                        THREAD_SUSPEND_RESUME | THREAD_QUERY_LIMITED_INFORMATION,
                        0,
                        entry.th32ThreadID,
                    )
                })?;
                // Thread IDs from a snapshot may be reused before OpenThread.
                if unsafe { GetProcessIdOfThread(thread.as_raw_handle()) } != process_id {
                    found = unsafe { Thread32Next(snapshot.as_raw_handle(), &mut entry) };
                    continue;
                }
                // Snapshot order is unspecified; do not assume the first
                // matching thread is the suspended primary thread.
                if unsafe { ResumeThread(thread.as_raw_handle()) } == u32::MAX {
                    return Err(io::Error::last_os_error());
                }
                resumed = true;
            }
            found = unsafe { Thread32Next(snapshot.as_raw_handle(), &mut entry) };
        }
        if resumed {
            Ok(())
        } else {
            Err(io::Error::other("Suspended worker thread was not found"))
        }
    }
}

#[cfg(unix)]
mod platform {
    use super::*;
    use std::os::unix::process::CommandExt;

    pub struct Scope(libc::pid_t);
    impl Scope {
        pub fn spawn(mut command: Command) -> io::Result<(Self, Child)> {
            let child = command.process_group(0).spawn()?;
            Ok((Self(child.id() as libc::pid_t), child))
        }
        pub fn has_exited(&self, _child: &mut Child) -> io::Result<bool> {
            // WNOWAIT reserves the root PID until group termination, avoiding
            // sending a signal to an unrelated reused process-group ID.
            let mut status: libc::siginfo_t = unsafe { std::mem::zeroed() };
            if unsafe {
                libc::waitid(
                    libc::P_PID,
                    self.0 as libc::id_t,
                    &mut status,
                    libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
                )
            } == -1
            {
                return Err(io::Error::last_os_error());
            }
            Ok(unsafe { status.si_pid() } != 0)
        }
        pub fn terminate(&self) -> io::Result<()> {
            if unsafe { libc::kill(-self.0, libc::SIGKILL) } == -1 {
                let error = io::Error::last_os_error();
                if error.raw_os_error() != Some(libc::ESRCH) {
                    return Err(error);
                }
            }
            Ok(())
        }
    }
}
