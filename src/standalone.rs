use std::ffi::{CString, c_char, c_int};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use anyhow::{Context, Result, bail};

unsafe extern "C" {
    fn _NSGetEnviron() -> *mut *mut *mut c_char;
}

type SetDisclaim = unsafe extern "C" fn(*mut libc::posix_spawnattr_t, c_int) -> c_int;

/// Runs this binary the way Claude Desktop does: without the permissions of the app that starts it.
/// macOS then looks for mailidx itself in its privacy lists. Returns whether it exited with 0.
pub fn run(exe: &Path, args: &[&str]) -> Result<bool> {
    // Not in the SDK headers, so it is looked up instead of linked.
    let symbol = unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"responsibility_spawnattrs_setdisclaim".as_ptr()) };
    if symbol.is_null() {
        bail!("this macOS version offers no way to check it");
    }
    let set_disclaim: SetDisclaim = unsafe { std::mem::transmute(symbol) };
    let path = CString::new(exe.as_os_str().as_bytes())?;
    let args = args.iter().map(|a| CString::new(*a)).collect::<Result<Vec<_>, _>>()?;
    let mut argv: Vec<*mut c_char> = std::iter::once(&path).chain(&args).map(|a| a.as_ptr().cast_mut()).collect();
    argv.push(std::ptr::null_mut());

    let mut pid = 0;
    let started = unsafe {
        let mut attr: libc::posix_spawnattr_t = std::mem::zeroed();
        let mut rc = libc::posix_spawnattr_init(&mut attr);
        if rc == 0 {
            rc = set_disclaim(&mut attr, 1);
            if rc == 0 {
                rc = libc::posix_spawn(&mut pid, path.as_ptr(), std::ptr::null(), &attr, argv.as_ptr(), *_NSGetEnviron());
            }
            libc::posix_spawnattr_destroy(&mut attr);
        }
        rc
    };
    if started != 0 {
        return Err(std::io::Error::from_raw_os_error(started)).context("cannot start the check");
    }
    let mut status = 0;
    while unsafe { libc::waitpid(pid, &mut status, 0) } < 0 {
        let e = std::io::Error::last_os_error();
        if e.kind() != std::io::ErrorKind::Interrupted {
            return Err(e).context("cannot wait for the check");
        }
    }
    Ok(libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0)
}
