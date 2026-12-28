// SPDX-License-Identifier: GPL-3.0-or-later
//! The few Linux system calls needed to read controllers, without a libc crate.
//! On other systems (only the tests run there) every call just fails.

use std::ffi::CString;
use std::io;
use std::path::Path;

pub const POLLIN: i16 = 0x001;
/// `POLLERR | POLLHUP | POLLNVAL`
pub const POLLGONE: i16 = 0x008 | 0x010 | 0x020;

const O_RDONLY: i32 = 0;
const O_WRONLY: i32 = 1;
const O_RDWR: i32 = 2;
const O_NONBLOCK: i32 = 0o4000;
const O_CLOEXEC: i32 = 0o2000000;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct PollFd {
    pub fd: i32,
    pub events: i16,
    pub revents: i16,
}

#[cfg(target_os = "linux")]
mod raw {
    use super::PollFd;
    use std::ffi::{c_char, c_int, c_ulong, c_void};

    unsafe extern "C" {
        pub fn open(path: *const c_char, flags: c_int, ...) -> c_int;
        pub fn close(fd: c_int) -> c_int;
        pub fn read(fd: c_int, buf: *mut c_void, len: usize) -> isize;
        pub fn write(fd: c_int, buf: *const c_void, len: usize) -> isize;
        pub fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
        pub fn poll(fds: *mut PollFd, count: c_ulong, timeout: c_int) -> c_int;
    }
}

#[cfg(not(target_os = "linux"))]
mod raw {
    use super::PollFd;
    use std::ffi::{c_char, c_void};

    pub unsafe fn open(_: *const c_char, _: i32) -> i32 {
        -1
    }
    pub unsafe fn close(_: i32) -> i32 {
        -1
    }
    pub unsafe fn read(_: i32, _: *mut c_void, _: usize) -> isize {
        -1
    }
    pub unsafe fn write(_: i32, _: *const c_void, _: usize) -> isize {
        -1
    }
    pub unsafe fn ioctl(_: i32, _: u64, _: *mut c_void) -> i32 {
        -1
    }
    pub unsafe fn poll(_: *mut PollFd, _: u64, timeout: i32) -> i32 {
        std::thread::sleep(std::time::Duration::from_millis(timeout.max(0) as u64));
        0
    }
}

/// `_IOC(dir, type, nr, size)`; `dir` is 1 for write, 2 for read, 3 for both.
pub const fn ioc(dir: u64, kind: u8, nr: u8, size: usize) -> u64 {
    dir << 30 | (size as u64) << 16 | (kind as u64) << 8 | nr as u64
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Read,
    Write,
    Both,
}

/// An open file, closed on drop.
#[derive(Debug)]
pub struct Fd(i32);

impl Fd {
    pub fn open(path: &Path, access: Access) -> io::Result<Self> {
        let path = CString::new(path.to_string_lossy().as_bytes()).map_err(|_| io::ErrorKind::InvalidInput)?;
        let mode = match access {
            Access::Read => O_RDONLY,
            Access::Write => O_WRONLY,
            Access::Both => O_RDWR,
        };
        // SAFETY: `path` is NUL-terminated and outlives the call.
        let fd = unsafe { raw::open(path.as_ptr(), mode | O_NONBLOCK | O_CLOEXEC) };
        if fd < 0 { Err(io::Error::last_os_error()) } else { Ok(Self(fd)) }
    }

    /// Takes over a file someone else opened for us; `None` for a negative number.
    pub fn from_raw(fd: i32) -> Option<Self> {
        (fd >= 0).then_some(Self(fd))
    }

    pub fn raw(&self) -> i32 {
        self.0
    }

    pub fn read(&self, buf: &mut [u8]) -> io::Result<usize> {
        // SAFETY: `buf` is writable for its whole length.
        let n = unsafe { raw::read(self.0, buf.as_mut_ptr().cast(), buf.len()) };
        if n < 0 { Err(io::Error::last_os_error()) } else { Ok(n as usize) }
    }

    pub fn write(&self, buf: &[u8]) -> io::Result<usize> {
        // SAFETY: `buf` is readable for its whole length.
        let n = unsafe { raw::write(self.0, buf.as_ptr().cast(), buf.len()) };
        if n < 0 { Err(io::Error::last_os_error()) } else { Ok(n as usize) }
    }

    /// An ioctl whose argument points to `arg`.
    ///
    /// # Safety
    /// The request must not touch more than `size_of_val(arg)` bytes.
    pub unsafe fn ioctl<T: ?Sized>(&self, request: u64, arg: &mut T) -> io::Result<i32> {
        let n = unsafe { raw::ioctl(self.0, request, (arg as *mut T).cast::<std::ffi::c_void>()) };
        if n < 0 { Err(io::Error::last_os_error()) } else { Ok(n) }
    }

    /// An ioctl that takes a plain number (or nothing).
    pub fn ioctl_value(&self, request: u64, value: usize) -> io::Result<i32> {
        // SAFETY: used only with requests that take their argument by value.
        let n = unsafe { raw::ioctl(self.0, request, value as *mut std::ffi::c_void) };
        if n < 0 { Err(io::Error::last_os_error()) } else { Ok(n) }
    }
}

impl Drop for Fd {
    fn drop(&mut self) {
        // SAFETY: this is the only owner.
        unsafe { raw::close(self.0) };
    }
}

/// Waits up to `timeout_ms` for input. A failed wait sleeps instead, so callers never spin.
pub fn poll(fds: &mut [PollFd], timeout_ms: i32) -> bool {
    // SAFETY: `fds` is a valid array of its own length.
    let n = unsafe { raw::poll(fds.as_mut_ptr(), fds.len() as _, timeout_ms) };
    if n < 0 {
        std::thread::sleep(std::time::Duration::from_millis(timeout_ms.max(1) as u64));
    }
    n > 0
}

pub fn would_block(err: &io::Error) -> bool {
    matches!(err.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted)
}
