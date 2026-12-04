// SPDX-License-Identifier: Apache-2.0
//
// Adapted from OpenAI Codex, codex-rs/linux-sandbox/src/seccomp.rs, at commit
// b5f14a17b37bfe554022d900ba130227377fc5f1 (blob
// 210c1f4dc158da13ea54e8a587d0168c0817fb29):
// https://github.com/openai/codex/blob/b5f14a17b37bfe554022d900ba130227377fc5f1/codex-rs/linux-sandbox/src/seccomp.rs
// Copyright 2025 OpenAI. Licensed under the Apache License, Version 2.0.
//
// Modified by the fuzukue contributors: this keeps the VM socket, io_uring and
// request_key rules from Codex's network sandbox modes. The classic BPF program
// is written with `libc` and installed on the Bubblewrap launcher before exec.

//! The system-call filter of Linux jobs.
//!
//! A network namespace does not confine VM sockets (`AF_VSOCK`), which reach the
//! virtual machine host and, under WSL2, Windows. io_uring can create sockets
//! without calling `socket`, and `request_key` can invoke host helpers that use
//! the network outside the job's namespace. The filter returns `EPERM` for
//! `socket` and `socketpair` with `AF_VSOCK`, for the three io_uring system calls,
//! and for `request_key`. Other address families and system calls pass, so a job
//! keeps its own IPv4, IPv6, Unix and netlink sockets.
//!
//! On x86_64 the x32 numbers of these calls are rejected too. A system call made
//! through another architecture's entry, such as 32-bit x86 or 32-bit Arm, kills
//! the process, because its numbers differ from the ones checked here.
//!
//! The filter belongs to the sandbox itself. Granting a job network access must
//! leave it in place: sharing the host network does not require VM sockets.

use std::io;

// `AUDIT_ARCH_*` values from `linux/audit.h`. Other targets have no reviewed table,
// and building the filter fails there.
const NATIVE_ARCH: Option<u32> = if cfg!(all(target_arch = "x86_64", target_pointer_width = "64")) {
    Some(0xc000_003e)
} else if cfg!(all(
    target_arch = "aarch64",
    target_pointer_width = "64",
    target_endian = "little"
)) {
    Some(0xc000_00b7)
} else {
    None
};

// x32 callers share x86_64's architecture value and mark their numbers with this
// bit. The denied calls have the same number in both ABIs once it is cleared.
const NUMBER_MASK: u32 = if cfg!(target_arch = "x86_64") {
    !0x4000_0000
} else {
    u32::MAX
};

// Byte offsets in `struct seccomp_data`. Both supported targets are little-endian,
// so the first word of an argument is its low half, which is what the kernel reads
// for an `int` such as the address family.
const NUMBER: u32 = 0;
const ARCH: u32 = 4;
const FIRST_ARGUMENT: u32 = 16;

/// A filter prepared before fork.
pub(super) struct Filter(Vec<libc::sock_filter>);

impl Filter {
    pub(super) fn new() -> io::Result<Self> {
        let arch = NATIVE_ARCH.ok_or(io::ErrorKind::Unsupported)?;
        let load = |offset| statement(libc::BPF_LD | libc::BPF_W | libc::BPF_ABS, offset);
        let give = |action| statement(libc::BPF_RET | libc::BPF_K, action);
        // Jumps skip `equal` or `different` following instructions.
        let compare = |value, equal, different| libc::sock_filter {
            code: (libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K) as u16,
            jt: equal,
            jf: different,
            k: value,
        };
        let deny = libc::SECCOMP_RET_ERRNO | libc::EPERM as u32;

        let mut program = vec![
            load(ARCH),
            compare(arch, 1, 0),
            give(libc::SECCOMP_RET_KILL_PROCESS),
            load(NUMBER),
            statement(libc::BPF_ALU | libc::BPF_AND | libc::BPF_K, NUMBER_MASK),
        ];
        for number in [
            libc::SYS_io_uring_setup,
            libc::SYS_io_uring_enter,
            libc::SYS_io_uring_register,
            libc::SYS_request_key,
        ] {
            program.extend([compare(number as u32, 0, 1), give(deny)]);
        }
        program.extend([
            compare(libc::SYS_socket as u32, 2, 0),
            compare(libc::SYS_socketpair as u32, 1, 0),
            give(libc::SECCOMP_RET_ALLOW),
            load(FIRST_ARGUMENT),
            compare(libc::AF_VSOCK as u32, 0, 1),
            give(deny),
            give(libc::SECCOMP_RET_ALLOW),
        ]);
        Ok(Self(program))
    }

    /// Irreversibly filters the calling thread and everything it later starts.
    /// Uses only system calls and `errno`, so it may run between fork and exec.
    pub(super) fn install(&mut self) -> io::Result<()> {
        let program = libc::sock_fprog {
            len: self.0.len() as u16,
            filter: self.0.as_mut_ptr(),
        };
        let (set, unused): (libc::c_ulong, libc::c_ulong) = (1, 0);
        // An unprivileged filter requires `no_new_privs`.
        if unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, set, unused, unused, unused) } != 0
            || unsafe {
                libc::syscall(
                    libc::SYS_seccomp,
                    libc::SECCOMP_SET_MODE_FILTER,
                    0u32,
                    &program,
                )
            } != 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

fn statement(code: u32, k: u32) -> libc::sock_filter {
    libc::sock_filter {
        code: code as u16,
        jt: 0,
        jf: 0,
        k,
    }
}
