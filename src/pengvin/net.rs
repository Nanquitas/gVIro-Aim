// SPDX-License-Identifier: GPL-3.0-or-later
//! The update check's web access, through PengVIn's own HTTPS helper.

use std::ffi::CString;
use std::sync::mpsc::{Sender, channel};
use std::time::Duration;

use super::abi::{HttpAnswer, HttpGet, PROGRAM_NETWORK, ProgramRun, ProgramStarted, Utf8};
use super::sys::{self, Fd, PollFd};
use super::{stopping, with_host};
use crate::update::CURRENT;

const TIMEOUT_MS: u32 = 20_000;
const TOAST_MS: u32 = 10_000;

type Answer = Result<String, String>;

unsafe extern "C" fn done(user: usize, _handle: i64, answer: *const HttpAnswer) {
    // SAFETY: `fetch` made `user` from this box, and the host calls this once.
    let tx = unsafe { Box::from_raw(user as *mut Sender<Answer>) };
    let result = if answer.is_null() {
        Err("no answer".into())
    } else {
        // SAFETY: the host lends the answer and its body for the call.
        let a = unsafe { &*answer };
        if a.error != 0 {
            Err(format!("request failed ({})", std::io::Error::from_raw_os_error(-a.error)))
        } else if a.status != 200 {
            Err(format!("HTTP status {}", a.status))
        } else {
            Ok(unsafe { Utf8 { data: a.body, len: a.len as usize }.to_string() })
        }
    };
    let _ = tx.send(result);
}

/// GETs `https://<host><path>` and returns the body of a 200 answer.
pub fn fetch(host: &str, path: &str, headers: &str) -> Answer {
    let url = format!("https://{host}{path}");
    let headers = format!("User-Agent: GyroAim/{CURRENT}\r\n{headers}");
    let (tx, rx) = channel();
    let user = Box::into_raw(Box::new(tx)) as usize;
    let request = HttpGet {
        size: size_of::<HttpGet>() as u32,
        timeout_ms: TIMEOUT_MS,
        connect_timeout_ms: 5_000,
        reserved: 0,
        url: Utf8::new(&url),
        headers: Utf8::new(&headers),
        body_cap: 1 << 20,
        done: Some(done),
        user,
    };
    let handle = with_host(|h| {
        let http = h.http?;
        // SAFETY: the host copies the request before it returns.
        Some(unsafe { http.get?(http.ctx, &request) })
    })
    .flatten();
    match handle {
        Some(n) if n > 0 => {
            rx.recv_timeout(Duration::from_millis(u64::from(TIMEOUT_MS) + 5_000)).unwrap_or_else(|_| Err("no answer in time".into()))
        }
        other => {
            // SAFETY: a refused request never calls `done`, so the box is still ours.
            drop(unsafe { Box::from_raw(user as *mut Sender<Answer>) });
            Err(match other {
                Some(n) => format!("PengVIn refused the request ({})", std::io::Error::from_raw_os_error(-n as i32)),
                None => "this PengVIn has no HTTPS for mods".into(),
            })
        }
    }
}

/// Opens a page in the player's browser, and shows its address in case that fails.
pub fn open_url(url: &str) {
    let text = format!("GyroAim: {url}");
    // SAFETY: the host copies the text during the call.
    with_host(|h| h.toast.map(|toast| unsafe { toast(h.ctx, Utf8::new(&text), TOAST_MS) }));
    let (Ok(program), Ok(address)) = (CString::new("xdg-open"), CString::new(url)) else {
        return;
    };
    let argv = [program.as_ptr(), address.as_ptr()];
    let run = ProgramRun {
        size: size_of::<ProgramRun>() as u32,
        argc: argv.len() as u32,
        argv: argv.as_ptr(),
        input: -1,
        extra: 0,
        flags: PROGRAM_NETWORK,
    };
    let mut started =
        ProgramStarted { size: size_of::<ProgramStarted>() as u32, pid: 0, output: -1, errors: -1, extra: [-1; 8] };
    let error = with_host(|h| {
        let programs = h.programs?;
        // SAFETY: both structs and the arguments outlive the call.
        Some(unsafe { programs.run?(programs.ctx, &run, &mut started) })
    })
    .flatten();
    match error {
        Some(0) => {
            let outputs: Vec<Fd> = [started.output, started.errors].into_iter().filter_map(Fd::from_raw).collect();
            let _ = std::thread::Builder::new().name("gyro-aim-browser".into()).spawn(move || drain(outputs));
        }
        Some(e) => tracing::warn!("GyroAim could not start xdg-open ({}); the page is {url}", std::io::Error::from_raw_os_error(e)),
        None => tracing::info!("GyroAim release page: {url}"),
    }
}

/// Keeps reading what the browser prints: closing its output could end it.
fn drain(mut outputs: Vec<Fd>) {
    let mut buf = [0u8; 4096];
    while !outputs.is_empty() && !stopping() {
        let mut fds: Vec<PollFd> = outputs.iter().map(|o| PollFd { fd: o.raw(), events: sys::POLLIN, revents: 0 }).collect();
        if !sys::poll(&mut fds, 1_000) {
            continue;
        }
        let mut ready = fds.iter().map(|f| f.revents != 0);
        outputs.retain(|o| {
            !ready.next().unwrap_or(false)
                || match o.read(&mut buf) {
                    Ok(n) => n > 0,
                    Err(err) => sys::would_block(&err),
                }
        });
    }
}
