// Benchmark helper, not part of the product. ru_maxrss survives exec, so a child spawned
// from Python reports Python's peak. This tiny launcher gives a truthful number.
use std::ffi::{c_int, c_long};
use std::process::{Command, Stdio};

#[repr(C)]
#[derive(Default)]
struct Rusage {
    times: [c_long; 4],
    ru_maxrss: c_long,
    rest: [c_long; 13],
}

unsafe extern "C" {
    fn wait4(pid: c_int, status: *mut c_int, options: c_int, usage: *mut Rusage) -> c_int;
}

fn main() {
    let program = std::env::args().nth(1).expect("program");
    let child = Command::new(program).stdout(Stdio::null()).spawn().expect("spawn");
    let (mut status, mut usage) = (0, Rusage::default());
    // SAFETY: both pointers are valid for the duration of the call.
    unsafe { wait4(child.id() as c_int, &mut status, 0, &mut usage) };
    println!("{}", usage.ru_maxrss);
}
