//! Wakes the main loop from another thread: an eventfd the loop polls alongside the
//! Wayland socket, so a finished decode lands without anything ticking meanwhile.

use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::sync::OnceLock;

use rustix::event::{EventfdFlags, eventfd};

static FD: OnceLock<OwnedFd> = OnceLock::new();

pub fn init() -> Option<BorrowedFd<'static>> {
    let fd = FD.get_or_init(|| eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK).expect("eventfd"));
    Some(fd.as_fd())
}

pub fn wake() {
    if let Some(fd) = FD.get() {
        let _ = rustix::io::write(fd, &1u64.to_ne_bytes());
    }
}

/// Clears the count after a wake, so the next poll sleeps again.
pub fn drain() {
    if let Some(fd) = FD.get() {
        let mut b = [0u8; 8];
        let _ = rustix::io::read(fd, &mut b);
    }
}
