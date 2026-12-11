//! Linux x86-64 syscall restrictions for the standalone QuickJS worker.
use libc::{
    sock_filter, sock_fprog, BPF_ABS, BPF_JEQ, BPF_JMP, BPF_K, BPF_LD, BPF_RET, BPF_W,
    SECCOMP_RET_ALLOW, SECCOMP_RET_ERRNO, SECCOMP_RET_KILL_PROCESS,
};
use std::io;

const AUDIT_ARCH_X86_64: u32 = 0xc000_003e;

fn instruction(code: u32, k: u32, jt: u8, jf: u8) -> sock_filter {
    sock_filter {
        code: code as u16,
        jt,
        jf,
        k,
    }
}

pub fn enter() -> io::Result<()> {
    // Everything outside this list, including process creation and all file and
    // socket opening syscalls, returns EPERM. The worker inherits only IPC stdio.
    let syscalls = [
        libc::SYS_read,
        libc::SYS_write,
        libc::SYS_close,
        libc::SYS_exit,
        libc::SYS_exit_group,
        libc::SYS_brk,
        libc::SYS_mmap,
        libc::SYS_munmap,
        libc::SYS_mremap,
        libc::SYS_mprotect,
        libc::SYS_madvise,
        libc::SYS_futex,
        libc::SYS_rt_sigreturn,
        libc::SYS_clock_gettime,
        libc::SYS_gettimeofday,
        libc::SYS_getrandom,
        libc::SYS_getpid,
        libc::SYS_gettid,
        libc::SYS_sched_yield,
    ];
    let mut filter = vec![
        // Load seccomp_data.arch before interpreting syscall numbers.
        instruction(BPF_LD | BPF_W | BPF_ABS, 4, 0, 0),
        instruction(BPF_JMP | BPF_JEQ | BPF_K, AUDIT_ARCH_X86_64, 1, 0),
        instruction(BPF_RET | BPF_K, SECCOMP_RET_KILL_PROCESS, 0, 0),
        instruction(BPF_LD | BPF_W | BPF_ABS, 0, 0, 0),
    ];
    for syscall in syscalls {
        filter.push(instruction(BPF_JMP | BPF_JEQ | BPF_K, syscall as u32, 0, 1));
        filter.push(instruction(BPF_RET | BPF_K, SECCOMP_RET_ALLOW, 0, 0));
    }
    filter.push(instruction(
        BPF_RET | BPF_K,
        SECCOMP_RET_ERRNO | libc::EPERM as u32,
        0,
        0,
    ));
    let program = sock_fprog {
        len: filter.len() as u16,
        filter: filter.as_mut_ptr(),
    };
    // SAFETY: the worker is single-threaded here. prctl copies the valid filter
    // synchronously, and the scalar arguments match the Linux syscall ABI.
    unsafe {
        if libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, 0u32) != 0
            || libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1usize, 0usize, 0usize, 0usize) != 0
            || libc::prctl(libc::PR_SET_DUMPABLE, 0usize, 0usize, 0usize, 0usize) != 0
            || libc::prctl(
                libc::PR_SET_SECCOMP,
                libc::SECCOMP_MODE_FILTER as usize,
                &program,
            ) != 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}
