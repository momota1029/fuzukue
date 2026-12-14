use super::{null, null_mut, wide};
use crate::{RunContext, RunOutcome};
use std::ffi::{OsStr, OsString};
use std::fs::{File, OpenOptions};
use std::io;
use std::mem::{size_of, size_of_val};
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{
    DuplicateHandle, DUPLICATE_SAME_ACCESS, ERROR_ACCESS_DENIED, ERROR_INSUFFICIENT_BUFFER, HANDLE,
    WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::{
    CreateWellKnownSid, EqualSid, GetTokenInformation, TokenAppContainerSid, TokenCapabilities,
    WinCapabilityInternetClientSid, PSID, SECURITY_CAPABILITIES, SECURITY_MAX_SID_SIZE,
    SID_AND_ATTRIBUTES, TOKEN_APPCONTAINER_INFORMATION, TOKEN_GROUPS, TOKEN_INFORMATION_CLASS,
    TOKEN_QUERY,
};
use windows_sys::Win32::System::JobObjects::{
    CreateJobObjectW, IsProcessInJob, JobObjectBasicAccountingInformation,
    JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
    TerminateJobObject, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows_sys::Win32::System::SystemServices::SE_GROUP_ENABLED;
use windows_sys::Win32::System::Threading::{
    CreateProcessW, DeleteProcThreadAttributeList, GetCurrentProcess, GetExitCodeProcess,
    InitializeProcThreadAttributeList, OpenProcessToken, ResumeThread, TerminateProcess,
    UpdateProcThreadAttribute, WaitForSingleObject, CREATE_NO_WINDOW, CREATE_SUSPENDED,
    CREATE_UNICODE_ENVIRONMENT, EXTENDED_STARTUPINFO_PRESENT, LPPROC_THREAD_ATTRIBUTE_LIST,
    PROCESS_INFORMATION, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROC_THREAD_ATTRIBUTE_JOB_LIST,
    PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, STARTF_USESTDHANDLES, STARTUPINFOEXW,
};

const POLL: Duration = Duration::from_millis(10);
const TERMINATION_TIMEOUT: Duration = Duration::from_secs(10);

pub(super) fn run(
    context: &RunContext<'_>,
    sid: PSID,
    cache: Option<PSID>,
    exe: &Path,
    cwd: &Path,
    environment: &mut [u16],
) -> io::Result<RunOutcome> {
    let job = Job::create()?;
    // Keep the capability SID and array alive through CreateProcessW and verification.
    let mut sid_storage = [0_u32; (SECURITY_MAX_SID_SIZE as usize).div_ceil(size_of::<u32>())];
    let mut capabilities = Vec::new();
    if context.allow_network {
        let sid = sid_storage.as_mut_ptr().cast();
        let mut len = size_of_val(&sid_storage) as u32;
        check(unsafe {
            CreateWellKnownSid(WinCapabilityInternetClientSid, null_mut(), sid, &mut len)
        })?;
        capabilities.push(SID_AND_ATTRIBUTES { Sid: sid, Attributes: SE_GROUP_ENABLED as u32 });
    }
    if let Some(sid) = cache {
        capabilities.push(SID_AND_ATTRIBUTES { Sid: sid, Attributes: SE_GROUP_ENABLED as u32 });
    }
    let security = SECURITY_CAPABILITIES {
        AppContainerSid: sid,
        Capabilities: if capabilities.is_empty() { null_mut() } else { capabilities.as_mut_ptr() },
        CapabilityCount: capabilities.len() as u32,
        ..Default::default()
    };
    let stdin = inherited(&File::open("NUL")?)?;
    let stdout = inherited(
        &OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(context.stdout)?,
    )?;
    let stderr = inherited(
        &OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(context.stderr)?,
    )?;
    if context.stop.reason().is_some() {
        return Ok(RunOutcome::Stopped { started: false });
    }
    let (process, thread) = job.spawn(
        exe,
        &context.command.argv[1..],
        cwd,
        environment,
        [stdin, stdout, stderr],
        Some(&security),
        CREATE_SUSPENDED,
    )?;

    let handle = process.as_raw_handle();
    if let Err(error) = verify(handle, &job, sid, &capabilities) {
        // The process is still suspended. Kill it directly as well, in case the
        // failed check was its membership in this particular Job.
        unsafe { TerminateProcess(handle, 1) };
        return Ok(
            if job.stop().is_ok()
                && exited(handle, TERMINATION_TIMEOUT.as_millis() as u32).is_ok_and(|done| done)
            {
                super::sandbox_unavailable(error)
            } else {
                RunOutcome::Unknown { started: false }
            },
        );
    }
    if context.stop.reason().is_some() {
        return Ok(confirmed(
            &job,
            handle,
            RunOutcome::Stopped { started: false },
            false,
        ));
    }
    // SAFETY: the thread is the freshly created, verified child's primary thread.
    if unsafe { ResumeThread(thread.as_raw_handle()) } == u32::MAX {
        return Ok(confirmed(
            &job,
            handle,
            super::sandbox_unavailable(io::Error::last_os_error()),
            false,
        ));
    }
    Ok(wait(context, &job, handle))
}

fn verify(process: HANDLE, job: &Job, sid: PSID, expected: &[SID_AND_ATTRIBUTES]) -> io::Result<()> {
    let mut in_job = 0;
    // SAFETY: handles are live, and in_job is writable for one BOOL.
    check(unsafe { IsProcessInJob(process, job.handle(), &mut in_job) })?;
    if in_job == 0 {
        return Err(io::Error::from_raw_os_error(ERROR_ACCESS_DENIED as i32));
    }
    let mut token = null_mut();
    check(unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) })?;
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    let token = token.as_raw_handle();
    let app_info = token_information(token, TokenAppContainerSid)?;
    let app =
        unsafe { (*app_info.as_ptr().cast::<TOKEN_APPCONTAINER_INFORMATION>()).TokenAppContainer };
    if app.is_null() || unsafe { EqualSid(sid, app) } == 0 {
        return Err(io::Error::from_raw_os_error(ERROR_ACCESS_DENIED as i32));
    }

    let capability_info = token_information(token, TokenCapabilities)?;
    // TOKEN_GROUPS starts with a DWORD count, and only a nonempty list has a first entry.
    let count = unsafe { *capability_info.as_ptr().cast::<u32>() };
    if count as usize == expected.len() {
        if count == 0 {
            return Ok(());
        }
        let groups = capability_info.as_ptr().cast::<TOKEN_GROUPS>();
        let capabilities = unsafe {
            std::slice::from_raw_parts(std::ptr::addr_of!((*groups).Groups).cast::<SID_AND_ATTRIBUTES>(), count as usize)
        };
        if expected.iter().all(|expected| capabilities.iter().any(|actual| {
            actual.Attributes & SE_GROUP_ENABLED as u32 != 0
                && unsafe { EqualSid(expected.Sid, actual.Sid) } != 0
        })) {
            return Ok(());
        }
    }
    Err(io::Error::from_raw_os_error(ERROR_ACCESS_DENIED as i32))
}

fn token_information(token: HANDLE, class: TOKEN_INFORMATION_CLASS) -> io::Result<Vec<usize>> {
    let mut size = 0;
    unsafe { GetTokenInformation(token, class, null_mut(), 0, &mut size) };
    if size == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut buffer = vec![0usize; (size as usize).div_ceil(size_of::<usize>())];
    check(unsafe {
        GetTokenInformation(token, class, buffer.as_mut_ptr().cast(), size, &mut size)
    })?;
    Ok(buffer)
}

pub(super) fn run_codex(
    context: &RunContext<'_>,
    codex: &Path,
    args: &[&str],
    environment: &[u16],
) -> io::Result<RunOutcome> {
    let job = Job::create()?;
    let stdin = inherited(&File::open("NUL")?)?;
    let stdout = inherited(&File::create_new(context.stdout)?)?;
    let stderr = inherited(&File::create_new(context.stderr)?)?;
    if context.stop.reason().is_some() {
        return Ok(RunOutcome::Stopped { started: false });
    }
    // Assign the launcher to a non-breakaway Job atomically at process creation.
    // Codex is responsible for the sandbox token and filesystem policy of its child.
    let (process, _) = job.spawn(
        codex,
        args,
        context.cwd,
        environment,
        [stdin, stdout, stderr],
        None,
        0,
    )?;
    Ok(wait(context, &job, process.as_raw_handle()))
}

fn wait(context: &RunContext<'_>, job: &Job, process: HANDLE) -> RunOutcome {
    let began = Instant::now();
    let timeout = Duration::from_millis(context.command.timeout);
    loop {
        if context.stop.reason().is_some() {
            return confirmed(job, process, RunOutcome::Stopped { started: true }, true);
        }
        let remaining = timeout.saturating_sub(began.elapsed());
        if remaining.is_zero() {
            return confirmed(job, process, RunOutcome::TimedOut, true);
        }
        match exited(process, remaining.min(POLL).as_millis().max(1) as u32) {
            Ok(false) => {}
            Ok(true) => {
                let mut code = 0;
                // SAFETY: the process is signaled and the exit code buffer is writable.
                let outcome = if unsafe { GetExitCodeProcess(process, &mut code) } == 0 {
                    RunOutcome::Unknown { started: true }
                } else {
                    RunOutcome::Exit(code as i32)
                };
                return confirmed(job, process, outcome, true);
            }
            Err(_) => return confirmed(job, process, RunOutcome::Unknown { started: true }, true),
        }
    }
}

fn confirmed(job: &Job, leader: HANDLE, outcome: RunOutcome, started: bool) -> RunOutcome {
    if job.stop().is_ok()
        && exited(leader, TERMINATION_TIMEOUT.as_millis() as u32).is_ok_and(|done| done)
    {
        outcome
    } else {
        RunOutcome::Unknown { started }
    }
}

fn exited(process: HANDLE, timeout: u32) -> io::Result<bool> {
    // SAFETY: the caller holds the process handle for the wait.
    match unsafe { WaitForSingleObject(process, timeout) } {
        WAIT_OBJECT_0 => Ok(true),
        WAIT_TIMEOUT => Ok(false),
        WAIT_FAILED => Err(io::Error::last_os_error()),
        _ => Err(io::Error::other("unexpected process wait status")),
    }
}

pub(crate) struct Job(OwnedHandle);

impl Job {
    pub(crate) fn for_decoder(child: &tokio::process::Child, bytes: usize) -> io::Result<Self> {
        use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
        let job = Self::with_memory_limit(Some(bytes))?;
        let process = child.raw_handle().ok_or(io::ErrorKind::BrokenPipe)?;
        // SAFETY: the borrowed child owns the process handle throughout this call.
        check(unsafe { AssignProcessToJobObject(job.handle(), process) })?;
        Ok(job)
    }

    pub(crate) fn create() -> io::Result<Self> {
        Self::with_memory_limit(None)
    }

    fn with_memory_limit(bytes: Option<usize>) -> io::Result<Self> {
        // SAFETY: null arguments request an unnamed, non-inheritable Job.
        let job = unsafe { CreateJobObjectW(null(), null()) };
        if job.is_null() {
            return Err(io::Error::last_os_error());
        }
        let job = Self(unsafe { OwnedHandle::from_raw_handle(job) });
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if let Some(bytes) = bytes {
            limits.BasicLimitInformation.LimitFlags |= windows_sys::Win32::System::JobObjects::JOB_OBJECT_LIMIT_PROCESS_MEMORY;
            limits.ProcessMemoryLimit = bytes;
        }
        // SAFETY: limits has the layout required by JobObjectExtendedLimitInformation.
        check(unsafe {
            SetInformationJobObject(
                job.handle(),
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                size_of_val(&limits) as u32,
            )
        })?;
        Ok(job)
    }

    pub(crate) fn attach(&self, child: &std::process::Child) -> io::Result<()> {
        use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;

        // SAFETY: The job and live child handles remain owned by their wrappers.
        check(unsafe { AssignProcessToJobObject(self.handle(), child.as_raw_handle()) })
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn(
        &self,
        exe: &Path,
        args: &[impl AsRef<str>],
        cwd: &Path,
        environment: &[u16],
        stdio: [OwnedHandle; 3],
        security: Option<&SECURITY_CAPABILITIES>,
        flags: u32,
    ) -> io::Result<(OwnedHandle, OwnedHandle)> {
        let mut line = command_line(exe, args);
        let exe = launch_path(exe);
        let cwd = launch_path(cwd);
        let jobs = [self.handle()];
        let handles = stdio.each_ref().map(AsRawHandle::as_raw_handle);
        let attributes = Attributes::new(2 + u32::from(security.is_some()))?;
        attributes.add(PROC_THREAD_ATTRIBUTE_JOB_LIST, &jobs)?;
        attributes.add(PROC_THREAD_ATTRIBUTE_HANDLE_LIST, &handles)?;
        if let Some(security) = security {
            attributes.add(PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, security)?;
        }
        let mut startup = STARTUPINFOEXW::default();
        startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        startup.StartupInfo.hStdInput = handles[0];
        startup.StartupInfo.hStdOutput = handles[1];
        startup.StartupInfo.hStdError = handles[2];
        startup.lpAttributeList = attributes.list;
        let mut info = PROCESS_INFORMATION::default();
        // SAFETY: the strings, handles and attributes stay live across creation.
        check(unsafe {
            CreateProcessW(
                exe.as_ptr(),
                line.as_mut_ptr(),
                null(),
                null(),
                1,
                CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT | CREATE_NO_WINDOW | flags,
                environment.as_ptr().cast(),
                cwd.as_ptr(),
                &startup.StartupInfo,
                &mut info,
            )
        })?;
        // SAFETY: a successful CreateProcessW transfers both handles to us.
        Ok(unsafe {
            (
                OwnedHandle::from_raw_handle(info.hProcess),
                OwnedHandle::from_raw_handle(info.hThread),
            )
        })
    }

    fn handle(&self) -> HANDLE {
        self.0.as_raw_handle()
    }

    pub(crate) fn active(&self) -> io::Result<u32> {
        let mut accounting = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        // SAFETY: accounting is writable and has the layout required by this class.
        check(unsafe {
            QueryInformationJobObject(
                self.handle(),
                JobObjectBasicAccountingInformation,
                (&mut accounting as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(),
                size_of_val(&accounting) as u32,
                null_mut(),
            )
        })?;
        Ok(accounting.ActiveProcesses)
    }

    pub(crate) fn stop(&self) -> io::Result<()> {
        if self.active()? == 0 {
            return Ok(());
        }
        // SAFETY: the handle is the privately owned Job with terminate rights.
        check(unsafe { TerminateJobObject(self.handle(), 1) })?;
        let began = Instant::now();
        while self.active()? != 0 {
            if began.elapsed() >= TERMINATION_TIMEOUT {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Windows Job still contains processes",
                ));
            }
            std::thread::sleep(POLL);
        }
        Ok(())
    }

    pub(crate) fn spawn_stdio(
        &self,
        executable: &OsStr,
        args: &[&str],
        cwd: &Path,
        environment: &[(&str, OsString)],
        stderr: Option<File>,
    ) -> io::Result<(std::process::ChildStdin, std::process::ChildStdout)> {
        let exe = resolve_executable(executable)?;
        let (child_stdin, stdin) = io::pipe()?;
        let (stdout, child_stdout) = io::pipe()?;
        let stderr = match stderr {
            Some(file) => file,
            None => OpenOptions::new().write(true).open("NUL")?,
        };
        let handles = [
            inherited(&child_stdin)?,
            inherited(&child_stdout)?,
            inherited(&stderr)?,
        ];
        // The app-server uses its own native sandbox for commands.
        self.spawn(&exe, args, cwd, &environment_block(environment), handles, None, 0)?;
        Ok((OwnedHandle::from(stdin).into(), OwnedHandle::from(stdout).into()))
    }
}

pub(super) fn resolve_executable(executable: &OsStr) -> io::Result<PathBuf> {
    let mut path = PathBuf::from(executable);
    if path.extension().is_none() {
        path.set_extension("exe");
    }
    if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("exe")) {
        if path.components().count() > 1 && path.is_file() {
            return std::path::absolute(path);
        }
        if path.components().count() == 1 {
            if let Some(candidate) = std::env::var_os("PATH")
                .iter()
                .flat_map(std::env::split_paths)
                .filter(|dir| dir.is_absolute())
                .map(|dir| dir.join(&path))
                .find(|candidate| candidate.is_file())
            {
                return Ok(candidate);
            }
        }
    }
    Err(io::Error::new(io::ErrorKind::NotFound, "Codex executable not found"))
}

pub(super) fn environment_block(environment: &[(&str, OsString)]) -> Vec<u16> {
    let mut variables: Vec<_> = environment.iter().collect();
    variables.sort_unstable_by_key(|(name, _)| name.to_ascii_uppercase());
    let mut block = Vec::new();
    for (name, value) in variables {
        block.extend(name.encode_utf16());
        block.push(b'=' as u16);
        block.extend(wide(value));
    }
    block.push(0);
    block
}

fn inherited(file: &impl AsRawHandle) -> io::Result<OwnedHandle> {
    let mut duplicate = null_mut();
    // SAFETY: the source is live and the duplicate is owned only on success.
    unsafe {
        let process = GetCurrentProcess();
        check(DuplicateHandle(
            process,
            file.as_raw_handle(),
            process,
            &mut duplicate,
            0,
            1,
            DUPLICATE_SAME_ACCESS,
        ))?;
        Ok(OwnedHandle::from_raw_handle(duplicate))
    }
}

struct Attributes {
    _buffer: Vec<usize>,
    list: LPPROC_THREAD_ATTRIBUTE_LIST,
}

impl Attributes {
    fn new(count: u32) -> io::Result<Self> {
        let mut size = 0;
        // SAFETY: a null list requests the required size.
        unsafe { InitializeProcThreadAttributeList(null_mut(), count, 0, &mut size) };
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(ERROR_INSUFFICIENT_BUFFER as i32) || size == 0 {
            return Err(error);
        }
        let mut buffer = vec![0usize; size.div_ceil(size_of::<usize>())];
        let list = buffer.as_mut_ptr().cast();
        // SAFETY: list points to aligned storage of at least the requested size.
        check(unsafe { InitializeProcThreadAttributeList(list, count, 0, &mut size) })?;
        Ok(Self {
            _buffer: buffer,
            list,
        })
    }

    fn add<T>(&self, key: u32, value: &T) -> io::Result<()> {
        // SAFETY: each caller supplies the layout required by key and keeps it
        // alive until the attribute list is deleted.
        check(unsafe {
            UpdateProcThreadAttribute(
                self.list,
                0,
                key as usize,
                (value as *const T).cast(),
                size_of_val(value),
                null_mut(),
                null_mut(),
            )
        })
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: the list is initialized and its allocation still lives.
        unsafe { DeleteProcThreadAttributeList(self.list) };
    }
}

fn check(success: i32) -> io::Result<()> {
    if success == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn launch_path(path: &Path) -> Vec<u16> {
    let mut path = wide(path.as_os_str());
    // Use ordinary drive paths where possible, including for cmd.exe's working directory.
    if path.starts_with(&[92, 92, 63, 92]) && path.get(5) == Some(&58) && path.len() <= 264 {
        path.drain(..4);
    }
    path
}

pub(crate) fn native_path(path: &Path) -> PathBuf {
    let units = launch_path(path);
    OsString::from_wide(&units[..units.len() - 1]).into()
}

fn command_line(exe: &Path, args: &[impl AsRef<str>]) -> Vec<u16> {
    let mut line = Vec::new();
    let exe = launch_path(exe);
    append_arg(&mut line, &exe[..exe.len() - 1]);
    for arg in args {
        line.push(b' ' as u16);
        let encoded = wide(OsStr::new(arg.as_ref()));
        append_arg(&mut line, &encoded[..encoded.len() - 1]);
    }
    line.push(0);
    line
}

fn append_arg(line: &mut Vec<u16>, arg: &[u16]) {
    const BACKSLASH: u16 = b'\\' as u16;
    const QUOTE: u16 = b'"' as u16;
    if !arg.is_empty() && !arg.iter().any(|c| matches!(*c, 9 | 32 | QUOTE)) {
        line.extend_from_slice(arg);
        return;
    }
    line.push(QUOTE);
    let mut backslashes = 0;
    for &unit in arg {
        if unit == BACKSLASH {
            backslashes += 1;
        } else {
            let count = if unit == QUOTE {
                2 * backslashes + 1
            } else {
                backslashes
            };
            line.extend(std::iter::repeat_n(BACKSLASH, count));
            line.push(unit);
            backslashes = 0;
        }
    }
    line.extend(std::iter::repeat_n(BACKSLASH, 2 * backslashes));
    line.push(QUOTE);
}
