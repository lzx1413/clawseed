//! Windows Job Object wrapper for reliable child process-tree cleanup.
//!
//! Assigning a spawned child to a job created with
//! `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` ensures that when the job handle is
//! closed (normal return, timeout, cancellation, panic, or process exit) the
//! child and all of its descendants are terminated.

#![cfg(windows)]

use std::io;
use std::os::windows::io::RawHandle;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject, TerminateJobObject,
};

pub struct JobObject {
    handle: HANDLE,
}

// The job handle is owned exclusively by one owner and Win32 job APIs accept
// handles from any thread.
unsafe impl Send for JobObject {}
unsafe impl Sync for JobObject {}

impl JobObject {
    pub fn new_kill_on_close() -> io::Result<Self> {
        // SAFETY: CreateJobObjectW with null pointers creates an anonymous job.
        let handle = unsafe { CreateJobObjectW(std::ptr::null_mut(), std::ptr::null()) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let job = Self { handle };
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: `info` is a valid initialized structure for the requested
        // information class and the handle is owned by `job`.
        let ok = unsafe {
            SetInformationJobObject(
                job.handle,
                JobObjectExtendedLimitInformation,
                (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(job)
    }

    pub fn assign_process(&self, process_handle: RawHandle) -> io::Result<()> {
        // SAFETY: both handles are valid while the job and process are alive.
        let ok = unsafe { AssignProcessToJobObject(self.handle, process_handle as HANDLE) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub fn terminate(&self, exit_code: u32) -> io::Result<()> {
        // SAFETY: `self.handle` is a valid job object handle.
        let ok = unsafe { TerminateJobObject(self.handle, exit_code) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

impl Drop for JobObject {
    fn drop(&mut self) {
        // SAFETY: the handle is owned by this wrapper and closed exactly once.
        unsafe {
            CloseHandle(self.handle);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_job_object() {
        let job = JobObject::new_kill_on_close().expect("job object creation should succeed");
        // Terminate with no assigned processes is a harmless no-op.
        let _ = job.terminate(1);
    }
}
