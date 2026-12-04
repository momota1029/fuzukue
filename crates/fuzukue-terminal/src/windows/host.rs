use crate::{
    launch::{push_windows_argument, push_wsl_arguments},
    TerminalSize, TerminalTarget,
};
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io,
    mem::{size_of, zeroed},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::PathBuf,
    ptr::{null, null_mut},
};
use windows_sys::{
    core::HRESULT,
    Win32::{
        Foundation::{WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT},
        System::{
            Console::{ClosePseudoConsole, CreatePseudoConsole, ResizePseudoConsole, COORD, HPCON},
            Pipes::CreatePipe,
            SystemInformation::GetSystemDirectoryW,
            Threading::{
                CreateProcessW, DeleteProcThreadAttributeList, GetExitCodeProcess,
                InitializeProcThreadAttributeList, TerminateProcess, UpdateProcThreadAttribute,
                WaitForSingleObject, EXTENDED_STARTUPINFO_PRESENT, LPPROC_THREAD_ATTRIBUTE_LIST,
                PROCESS_INFORMATION, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, STARTUPINFOEXW,
            },
        },
    },
};

pub(super) struct Launch {
    program: Vec<u16>,
    command_line: Vec<u16>,
    directory: Option<Vec<u16>>,
}

impl Launch {
    pub(super) fn new(target: TerminalTarget) -> io::Result<Self> {
        let (executable, directory) = match &target {
            TerminalTarget::Native { working_directory } => {
                if !working_directory.is_absolute() {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "a Windows terminal requires an absolute working directory",
                    ));
                }
                (
                    r"WindowsPowerShell\v1.0\powershell.exe",
                    Some(wide_string(working_directory.as_os_str())?),
                )
            }
            TerminalTarget::Wsl { .. } => ("wsl.exe", None),
        };
        let path = system_directory()?.join(executable);
        let program = wide_string(path.as_os_str())?;
        let mut command_line = Vec::new();
        push_windows_argument(&mut command_line, path.as_os_str().encode_wide());
        match target {
            TerminalTarget::Native { .. } => {
                for arg in ["-NoLogo", "-NoProfile"] {
                    push_windows_argument(&mut command_line, arg.encode_utf16());
                }
            }
            TerminalTarget::Wsl {
                distribution,
                working_directory,
            } => push_wsl_arguments(
                &mut command_line,
                distribution.as_deref(),
                &working_directory,
            )?,
        }
        command_line.push(0);
        Ok(Self {
            program,
            command_line,
            directory,
        })
    }
}

pub(super) struct Console(HPCON);

impl Console {
    pub(super) fn create(size: TerminalSize) -> io::Result<(Self, ConsolePipes)> {
        let (input_read, input_write) = pipe()?;
        let (output_read, output_write) = pipe()?;
        let mut handle = 0;
        // SAFETY: both ends passed to ConPTY are live synchronous pipe handles.
        check_hresult(unsafe {
            CreatePseudoConsole(
                coord(size),
                input_read.as_raw_handle(),
                output_write.as_raw_handle(),
                0,
                &mut handle,
            )
        })?;
        Ok((
            Self(handle),
            ConsolePipes {
                input: File::from(input_write),
                output: File::from(output_read),
                console_input: input_read,
                console_output: output_write,
            },
        ))
    }

    pub(super) fn spawn(&self, mut launch: Launch) -> io::Result<Process> {
        let attributes = Attributes::new(self.0)?;
        // SAFETY: these Win32 structs permit zero initialization.
        let mut startup: STARTUPINFOEXW = unsafe { zeroed() };
        let mut process: PROCESS_INFORMATION = unsafe { zeroed() };
        startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        // Prevent inherited standard handles from bypassing ConPTY when the
        // desktop process itself starts with redirected input or output.
        startup.StartupInfo.dwFlags = windows_sys::Win32::System::Threading::STARTF_USESTDHANDLES;
        startup.lpAttributeList = attributes.list;
        let directory = launch.directory.as_ref().map_or(null(), |dir| dir.as_ptr());
        // SAFETY: all string buffers are NUL terminated and live across the call.
        // The command line is writable and the attribute list remains initialized.
        if unsafe {
            CreateProcessW(
                launch.program.as_ptr(),
                launch.command_line.as_mut_ptr(),
                null(),
                null(),
                0,
                EXTENDED_STARTUPINFO_PRESENT,
                null(),
                directory,
                &startup.StartupInfo,
                &mut process,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a successful CreateProcessW transfers ownership of both handles.
        unsafe {
            drop(OwnedHandle::from_raw_handle(process.hThread));
            Ok(Process(OwnedHandle::from_raw_handle(process.hProcess)))
        }
    }

    pub(super) fn resize(&self, size: TerminalSize) -> io::Result<()> {
        // SAFETY: self owns the live pseudoconsole handle.
        check_hresult(unsafe { ResizePseudoConsole(self.0, coord(size)) })
    }
}

impl Drop for Console {
    fn drop(&mut self) {
        // SAFETY: this is the sole owner and ClosePseudoConsole releases the handle.
        unsafe { ClosePseudoConsole(self.0) };
    }
}

pub(super) struct ConsolePipes {
    pub input: File,
    pub output: File,
    // Keep these live until the shell is attached to the pseudoconsole.
    pub console_input: OwnedHandle,
    pub console_output: OwnedHandle,
}

pub(super) struct Process(OwnedHandle);

impl Process {
    pub(super) fn wait(&self, timeout_ms: u32) -> io::Result<Option<u32>> {
        // SAFETY: the process handle remains open for both calls.
        unsafe {
            match WaitForSingleObject(self.0.as_raw_handle(), timeout_ms) {
                WAIT_TIMEOUT => Ok(None),
                WAIT_FAILED => Err(io::Error::last_os_error()),
                WAIT_OBJECT_0 => {
                    let mut code = 0;
                    if GetExitCodeProcess(self.0.as_raw_handle(), &mut code) == 0 {
                        return Err(io::Error::last_os_error());
                    }
                    Ok(Some(code))
                }
                _ => Err(io::Error::other("unexpected process wait result")),
            }
        }
    }

    pub(super) fn terminate(&self) -> io::Result<()> {
        // SAFETY: the process handle is owned by self.
        if unsafe { TerminateProcess(self.0.as_raw_handle(), 1) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

struct Attributes {
    list: LPPROC_THREAD_ATTRIBUTE_LIST,
    // The opaque list requires pointer-aligned storage and borrows this buffer.
    _storage: Vec<usize>,
}

impl Attributes {
    fn new(console: HPCON) -> io::Result<Self> {
        let mut bytes = 0;
        // SAFETY: with a null list the OS only writes the required size.
        unsafe { InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut bytes) };
        if bytes == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut storage = vec![0usize; bytes.div_ceil(size_of::<usize>())];
        let list = storage.as_mut_ptr().cast();
        // SAFETY: the buffer is aligned and covers the size returned by Win32.
        if unsafe { InitializeProcThreadAttributeList(list, 1, 0, &mut bytes) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let attributes = Self {
            list,
            _storage: storage,
        };
        // SAFETY: this attribute takes the pseudoconsole handle as its value.
        if unsafe {
            UpdateProcThreadAttribute(
                list,
                0,
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                console as _,
                size_of::<HPCON>(),
                null_mut(),
                null(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(attributes)
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: the initialized attribute list still points into _storage.
        unsafe { DeleteProcThreadAttributeList(self.list) };
    }
}

fn coord(size: TerminalSize) -> COORD {
    COORD {
        X: size.columns,
        Y: size.rows,
    }
}

fn pipe() -> io::Result<(OwnedHandle, OwnedHandle)> {
    let mut read = null_mut();
    let mut write = null_mut();
    // SAFETY: the two out pointers are writable. Null attributes create
    // non-inheritable handles, passed to ConPTY explicitly.
    if unsafe { CreatePipe(&mut read, &mut write, null(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the successful call transfers ownership of both handles.
    unsafe {
        Ok((
            OwnedHandle::from_raw_handle(read),
            OwnedHandle::from_raw_handle(write),
        ))
    }
}

fn wide_string(value: &OsStr) -> io::Result<Vec<u16>> {
    let mut wide: Vec<_> = value.encode_wide().collect();
    if wide.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "path contains NUL",
        ));
    }
    wide.push(0);
    Ok(wide)
}

fn system_directory() -> io::Result<PathBuf> {
    let mut buffer = vec![0; 260];
    loop {
        // SAFETY: we pass a mutable buffer sized in UTF-16 code units.
        let len = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
        match len {
            0 => return Err(io::Error::last_os_error()),
            len if len < buffer.len() => return Ok(OsString::from_wide(&buffer[..len]).into()),
            len => buffer.resize(len + 1, 0),
        }
    }
}

fn check_hresult(code: HRESULT) -> io::Result<()> {
    if code >= 0 {
        Ok(())
    } else if code as u32 & 0xffff_0000 == 0x8007_0000 {
        Err(io::Error::from_raw_os_error(code & 0xffff))
    } else {
        Err(io::Error::other(format!(
            "ConPTY returned HRESULT {code:#010x}"
        )))
    }
}
