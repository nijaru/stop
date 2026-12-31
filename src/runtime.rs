//! Shared interruption for shell reports and the event-driven dashboard.

use std::io;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

#[derive(Clone, Default)]
pub struct Cancellation(Arc<Signal>);

#[derive(Default)]
struct Signal {
    interrupted: AtomicBool,
    wake: tokio::sync::Notify,
}

impl Cancellation {
    pub fn install() -> Result<Self, ctrlc::Error> {
        let cancel = Self::default();
        let signal = cancel.0.clone();
        ctrlc::set_handler(move || {
            signal.interrupted.store(true, Ordering::Release);
            signal.wake.notify_waiters();
        })?;
        Ok(cancel)
    }
    pub fn interrupted(&self) -> bool {
        self.0.interrupted.load(Ordering::Acquire)
    }
    /// Register before checking the flag so an interrupt cannot be lost.
    pub async fn cancelled(&self) {
        let wake = self.0.wake.notified();
        if !self.interrupted() {
            wake.await;
        }
    }
    /// Returns false on interruption; propagates early stdout closure.
    pub fn wait_until(&self, deadline: Instant) -> io::Result<bool> {
        loop {
            if stdout_closed() {
                return Err(io::Error::from(io::ErrorKind::BrokenPipe));
            }
            if self.interrupted() {
                return Ok(false);
            }
            let Some(delay) = deadline.checked_duration_since(Instant::now()) else {
                return Ok(true);
            };
            std::thread::sleep(delay.min(Duration::from_millis(20)));
        }
    }
}

#[cfg(unix)]
fn stdout_closed() -> bool {
    let mut fd = libc::pollfd {
        fd: libc::STDOUT_FILENO,
        events: libc::POLLOUT,
        revents: 0,
    };
    // SAFETY: fd points to one initialized pollfd; timeout zero never blocks.
    unsafe { libc::poll(&mut fd, 1, 0) > 0 && fd.revents & (libc::POLLERR | libc::POLLHUP) != 0 }
}
#[cfg(not(unix))]
fn stdout_closed() -> bool {
    false
}
