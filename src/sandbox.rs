//! Kernel confinement (Landlock + seccomp-BPF) and the libc calls that need FFI.
//! This is the only module allowed to use `unsafe` (see ADR 0002).

use std::ffi::{c_char, c_int, c_long, c_void};
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use crate::paths::O_NOFOLLOW;

unsafe extern "C" {
    fn prctl(option: c_int, ...) -> c_int;
    fn syscall(number: c_long, ...) -> c_long;
    fn tzset();
    fn localtime_r(time: *const i64, result: *mut Tm) -> *mut Tm;
}

/// glibc/musl `struct tm`; only `tm_gmtoff` is read.
#[repr(C)]
struct Tm {
    fields: [c_int; 9],
    tm_gmtoff: c_long,
    tm_zone: *const c_char,
}

// Landlock syscalls share their numbers across architectures.
const SYS_LANDLOCK_CREATE_RULESET: c_long = 444;
const SYS_LANDLOCK_ADD_RULE: c_long = 445;
const SYS_LANDLOCK_RESTRICT_SELF: c_long = 446;
const LANDLOCK_CREATE_RULESET_VERSION: u32 = 1;
const LANDLOCK_RULE_PATH_BENEATH: c_int = 1;

const FS_WRITE_FILE: u64 = 1 << 1;
const FS_READ_FILE: u64 = 1 << 2;
const FS_READ_DIR: u64 = 1 << 3;
const FS_REMOVE_FILE: u64 = 1 << 5;
const FS_MAKE_REG: u64 = 1 << 8;
const FS_REFER: u64 = 1 << 13;
const FS_TRUNCATE: u64 = 1 << 14;
const FS_IOCTL_DEV: u64 = 1 << 15;

const PR_SET_NO_NEW_PRIVS: c_int = 38;
const PR_SET_SECCOMP: c_int = 22;
const SECCOMP_MODE_FILTER: c_int = 2;
const SECCOMP_RET_KILL_PROCESS: u32 = 0x8000_0000;
const SECCOMP_RET_ERRNO_EPERM: u32 = 0x0005_0000 | EPERM as u32;
const SECCOMP_RET_ALLOW: u32 = 0x7fff_0000;
const BPF_LD_W_ABS: u16 = 0x20;
const BPF_JEQ_K: u16 = 0x15;
const BPF_JGE_K: u16 = 0x35;
const BPF_RET_K: u16 = 0x06;

const EPERM: i32 = 1;
const O_PATH: c_int = 0o10000000;
const AF_INET: c_long = 2;
const SOCK_STREAM: c_long = 1;
const SIGCHLD: c_long = 17;

#[cfg(target_arch = "aarch64")]
mod arch {
    use std::ffi::c_long;

    pub const SUPPORTED: bool = true;
    pub const AUDIT_ARCH: u32 = 0xC000_00B7;
    pub const SYS_SOCKET: c_long = 198;
    pub const SYS_CONNECT: c_long = 203;
    pub const SYS_EXECVE: c_long = 221;
    pub const SYS_CLONE: c_long = 220;
    pub const SYS_CLONE3: c_long = 435;
    pub const SYS_EXIT_GROUP: c_long = 94;
    pub const SYS_FCHMOD: c_long = 52;
    pub const SYS_KILL: c_long = 129;
    pub const SYS_IOCTL: c_long = 29;
    pub const X32_BIT: Option<u32> = None;
    pub const DENIED: &[u32] = &[
        198, 199, 200, 201, 202, 203, 204, 205, 206, 207, 208, 209, 210, 211, 212, 242, 243,
        269, // sockets
        221, 281, 220, 435, // exec and process creation
        117, 270, 271, // ptrace and process_vm
        425, 426, 427, // io_uring
        97, 268, 40, 280, 241, 279, // unshare, setns, mount, bpf, perf, memfd
        52, 53, 452, 54, 55, 88, // chmod, chown and timestamps: Landlock does not cover them
        5, 6, 7, 14, 15, 16, 463, 466, // extended attributes
        129, 130, 131, 138, 240, // signals to other processes
        434, 424, 438, // pidfd
        217, 218, 219, 447, // kernel keyring, memfd_secret
        45, 29, // truncate by path, ioctl
    ];
}

#[cfg(target_arch = "x86_64")]
mod arch {
    use std::ffi::c_long;

    pub const SUPPORTED: bool = true;
    pub const AUDIT_ARCH: u32 = 0xC000_003E;
    pub const SYS_SOCKET: c_long = 41;
    pub const SYS_CONNECT: c_long = 42;
    pub const SYS_EXECVE: c_long = 59;
    pub const SYS_CLONE: c_long = 56;
    pub const SYS_CLONE3: c_long = 435;
    pub const SYS_EXIT_GROUP: c_long = 231;
    pub const SYS_FCHMOD: c_long = 91;
    pub const SYS_KILL: c_long = 62;
    pub const SYS_IOCTL: c_long = 16;
    pub const X32_BIT: Option<u32> = Some(0x4000_0000);
    pub const DENIED: &[u32] = &[
        41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 288, 299, 307, // sockets
        59, 322, 56, 57, 58, 435, // exec and process creation
        101, 310, 311, // ptrace and process_vm
        425, 426, 427, // io_uring
        272, 308, 165, 321, 298, 319, // unshare, setns, mount, bpf, perf, memfd
        90, 91, 92, 93, 94, 268, 260, 452, 280, 132, 235, 261, // chmod, chown and timestamps
        188, 189, 190, 197, 198, 199, 463, 466, // extended attributes
        62, 200, 234, 129, 297, // signals to other processes
        434, 424, 438, // pidfd
        248, 249, 250, 447, // kernel keyring, memfd_secret
        76, 16, // truncate by path, ioctl
    ];
}

#[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
mod arch {
    use std::ffi::c_long;

    pub const SUPPORTED: bool = false;
    pub const AUDIT_ARCH: u32 = 0;
    pub const SYS_SOCKET: c_long = -1;
    pub const SYS_CONNECT: c_long = -1;
    pub const SYS_EXECVE: c_long = -1;
    pub const SYS_CLONE: c_long = -1;
    pub const SYS_CLONE3: c_long = -1;
    pub const SYS_EXIT_GROUP: c_long = -1;
    pub const SYS_FCHMOD: c_long = -1;
    pub const SYS_KILL: c_long = -1;
    pub const SYS_IOCTL: c_long = -1;
    pub const X32_BIT: Option<u32> = None;
    pub const DENIED: &[u32] = &[];
}

#[repr(C)]
struct SockFilter {
    code: u16,
    jt: u8,
    jf: u8,
    k: u32,
}

#[repr(C)]
struct SockFprog {
    len: u16,
    filter: *const SockFilter,
}

#[repr(C)]
struct RulesetAttr {
    handled_access_fs: u64,
}

#[repr(C, packed)]
struct PathBeneathAttr {
    allowed_access: u64,
    parent_fd: i32,
}

/// Directories the process may touch after confinement.
#[derive(Debug, Default)]
pub struct Policy {
    pub read: Vec<PathBuf>,
    pub write: Vec<PathBuf>,
}

/// Which layers were applied. Anything false surfaces as `⚠sbx` (NFR-6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Applied {
    pub landlock: bool,
    pub seccomp: bool,
}

impl Applied {
    pub fn full(self) -> bool {
        self.landlock && self.seccomp
    }
}

/// Loads the timezone while the file is still reachable, then confines the process.
pub fn apply(policy: &Policy) -> Applied {
    // SAFETY: tzset takes no arguments and the process is single-threaded here.
    unsafe { tzset() };
    let no_new_privs = {
        // SAFETY: PR_SET_NO_NEW_PRIVS takes only integer arguments.
        unsafe { prctl(PR_SET_NO_NEW_PRIVS, 1 as c_long, 0 as c_long, 0 as c_long, 0 as c_long) == 0 }
    };
    if !no_new_privs {
        return Applied { landlock: false, seccomp: false };
    }
    Applied { landlock: apply_landlock(policy).is_ok(), seccomp: apply_seccomp().is_ok() }
}

fn apply_landlock(policy: &Policy) -> io::Result<()> {
    // SAFETY: a null attr with size 0 and the VERSION flag is the documented ABI query.
    let abi = unsafe {
        syscall(
            SYS_LANDLOCK_CREATE_RULESET,
            std::ptr::null::<c_void>(),
            0 as c_long,
            LANDLOCK_CREATE_RULESET_VERSION as c_long,
        )
    };
    if abi < 1 {
        return Err(io::Error::last_os_error());
    }
    let mut handled: u64 = (1 << 13) - 1;
    if abi >= 2 {
        handled |= FS_REFER;
    }
    if abi >= 3 {
        handled |= FS_TRUNCATE;
    }
    if abi >= 5 {
        handled |= FS_IOCTL_DEV;
    }
    let attr = RulesetAttr { handled_access_fs: handled };
    // SAFETY: attr outlives the call and the size matches its layout.
    let ruleset = unsafe {
        syscall(
            SYS_LANDLOCK_CREATE_RULESET,
            &attr as *const RulesetAttr,
            std::mem::size_of::<RulesetAttr>() as c_long,
            0 as c_long,
        )
    };
    if ruleset < 0 {
        return Err(io::Error::last_os_error());
    }

    let read_access = FS_READ_FILE | FS_READ_DIR;
    let mut write_access = read_access | FS_WRITE_FILE | FS_MAKE_REG | FS_REMOVE_FILE;
    if abi >= 3 {
        write_access |= FS_TRUNCATE;
    }
    let rules = policy
        .read
        .iter()
        .map(|p| (p, read_access))
        .chain(policy.write.iter().map(|p| (p, write_access)));
    for (path, access) in rules {
        // A missing directory simply stays inaccessible.
        let Ok(dir) = OpenOptions::new().read(true).custom_flags(O_PATH | O_NOFOLLOW).open(path) else {
            continue;
        };
        let rule = PathBeneathAttr { allowed_access: access, parent_fd: dir.as_raw_fd() };
        // SAFETY: rule and dir outlive the call; ruleset is a valid fd.
        let added = unsafe {
            syscall(
                SYS_LANDLOCK_ADD_RULE,
                ruleset,
                LANDLOCK_RULE_PATH_BENEATH as c_long,
                &rule as *const PathBeneathAttr,
                0 as c_long,
            )
        };
        if added != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    // SAFETY: ruleset is a valid fd and no flags are defined for this use.
    if unsafe { syscall(SYS_LANDLOCK_RESTRICT_SELF, ruleset, 0 as c_long) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn apply_seccomp() -> io::Result<()> {
    if !arch::SUPPORTED {
        return Err(io::Error::from(ErrorKind::Unsupported));
    }
    let stmt = |code, k| SockFilter { code, jt: 0, jf: 0, k };
    let mut filter = vec![
        stmt(BPF_LD_W_ABS, 4), // seccomp_data.arch
        SockFilter { code: BPF_JEQ_K, jt: 1, jf: 0, k: arch::AUDIT_ARCH },
        stmt(BPF_RET_K, SECCOMP_RET_KILL_PROCESS),
        stmt(BPF_LD_W_ABS, 0), // seccomp_data.nr
    ];
    if let Some(x32) = arch::X32_BIT {
        filter.push(SockFilter { code: BPF_JGE_K, jt: 0, jf: 1, k: x32 });
        filter.push(stmt(BPF_RET_K, SECCOMP_RET_ERRNO_EPERM));
    }
    for &nr in arch::DENIED {
        filter.push(SockFilter { code: BPF_JEQ_K, jt: 0, jf: 1, k: nr });
        filter.push(stmt(BPF_RET_K, SECCOMP_RET_ERRNO_EPERM));
    }
    filter.push(stmt(BPF_RET_K, SECCOMP_RET_ALLOW));
    let prog = SockFprog { len: filter.len() as u16, filter: filter.as_ptr() };
    // SAFETY: prog and filter outlive the call; the kernel copies the program.
    if unsafe { prctl(PR_SET_SECCOMP, SECCOMP_MODE_FILTER as c_long, &prog as *const SockFprog) } != 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Seconds east of UTC for the local timezone at `time` (epoch seconds).
pub fn utc_offset(time: i64) -> i64 {
    let mut tm = Tm { fields: [0; 9], tm_gmtoff: 0, tm_zone: std::ptr::null() };
    // SAFETY: both pointers are valid for the duration of the call.
    let result = unsafe { localtime_r(&time, &mut tm) };
    if result.is_null() { 0 } else { tm.tm_gmtoff as i64 }
}

fn denied_with_eperm(ret: c_long) -> bool {
    ret == -1 && io::Error::last_os_error().raw_os_error() == Some(EPERM)
}

/// `blocked`, `absent` (nothing to protect) or `ALLOWED`.
fn open_result(path: &Path) -> &'static str {
    match File::open(path) {
        Err(e) if e.kind() == ErrorKind::PermissionDenied => "blocked",
        Err(e) if e.kind() == ErrorKind::NotFound => "absent",
        _ => "ALLOWED",
    }
}

fn report(out: &mut impl Write, key: &str, value: &str) {
    let _ = writeln!(out, "{key}: {value}");
}

fn blocked(out: &mut impl Write, key: &str, is_blocked: bool, all_ok: &mut bool) {
    *all_ok &= is_blocked;
    report(out, key, if is_blocked { "blocked" } else { "ALLOWED" });
}

/// Proves the confinement from inside the confined process. Returns true when every
/// forbidden operation failed and every allowed one worked.
pub fn selftest(applied: Applied, config_dir: Option<&Path>, policy: &Policy, out: &mut impl Write) -> bool {
    let mut ok = applied.full();
    report(out, "landlock", if applied.landlock { "active" } else { "INACTIVE" });
    report(out, "seccomp", if applied.seccomp { "active" } else { "INACTIVE" });

    // SAFETY: integer-only arguments; a returned fd would only leak until exit.
    let socket = unsafe { syscall(arch::SYS_SOCKET, AF_INET, SOCK_STREAM, 0 as c_long) };
    blocked(out, "socket", denied_with_eperm(socket), &mut ok);

    // An unfiltered connect on fd -1 reports EBADF, so EPERM can only come from the filter.
    // SAFETY: the kernel rejects the call before reading the null address.
    let connect = unsafe { syscall(arch::SYS_CONNECT, -1 as c_long, std::ptr::null::<c_void>(), 0 as c_long) };
    blocked(out, "connect", denied_with_eperm(connect), &mut ok);

    let program = c"/bin/true";
    let argv = [program.as_ptr(), std::ptr::null()];
    let envp = [std::ptr::null::<c_char>()];
    // SAFETY: all pointers are valid, NUL-terminated and live across the call. If the
    // sandbox were broken this process would be replaced, and the missing report lines
    // would fail the test that reads them.
    let execve = unsafe { syscall(arch::SYS_EXECVE, program.as_ptr(), argv.as_ptr(), envp.as_ptr()) };
    blocked(out, "execve", denied_with_eperm(execve), &mut ok);

    // SAFETY: fork-like clone; a child, if ever created, exits immediately.
    let clone = unsafe { syscall(arch::SYS_CLONE, SIGCHLD, 0 as c_long, 0 as c_long, 0 as c_long, 0 as c_long) };
    if clone == 0 {
        // SAFETY: exit_group takes only an integer and does not return.
        unsafe { syscall(arch::SYS_EXIT_GROUP, 0 as c_long) };
    }
    // SAFETY: the kernel rejects the null args pointer if the filter lets it through.
    let clone3 = unsafe { syscall(arch::SYS_CLONE3, std::ptr::null::<c_void>(), 0 as c_long) };
    blocked(out, "clone", denied_with_eperm(clone) && denied_with_eperm(clone3), &mut ok);

    if let Some(config) = config_dir {
        let result = open_result(&config.join(".credentials.json"));
        report(out, "credentials", result);
        ok &= result != "ALLOWED";
    }
    let outside = open_result(Path::new("/etc/passwd"));
    report(out, "outside", outside);
    ok &= outside != "ALLOWED";

    // An unfiltered call on fd -1 reports EBADF, so EPERM can only come from the filter.
    // SAFETY: integer-only arguments that cannot affect anything.
    let chmod = unsafe { syscall(arch::SYS_FCHMOD, -1 as c_long, 0 as c_long) };
    blocked(out, "chmod", denied_with_eperm(chmod), &mut ok);
    // SAFETY: signal 0 only checks permission and delivers nothing.
    let kill = unsafe { syscall(arch::SYS_KILL, std::process::id() as c_long, 0 as c_long) };
    blocked(out, "kill", denied_with_eperm(kill), &mut ok);
    // SAFETY: as with chmod, the invalid fd makes this harmless if it is not filtered.
    let ioctl = unsafe { syscall(arch::SYS_IOCTL, -1 as c_long, 0 as c_long) };
    blocked(out, "ioctl", denied_with_eperm(ioctl), &mut ok);

    for dir in &policy.read {
        if !dir.exists() {
            report(out, "projects", "absent");
            continue;
        }
        let readable = fs::read_dir(dir).is_ok();
        report(out, "projects", if readable { "readable" } else { "unreadable" });
        // A read-only directory must refuse writes.
        let probe = dir.join(".mclaude-selftest");
        let write_blocked = matches!(fs::write(&probe, b""), Err(e) if e.kind() == ErrorKind::PermissionDenied);
        blocked(out, "projects-write", write_blocked, &mut ok);
        ok &= readable;
    }
    for dir in &policy.write {
        let probe = dir.join(format!(".selftest.{}", std::process::id()));
        let writable = fs::write(&probe, b"").is_ok() && fs::remove_file(&probe).is_ok();
        report(out, "state", if writable { "writable" } else { "unwritable" });
        ok &= writable;
    }
    ok
}
