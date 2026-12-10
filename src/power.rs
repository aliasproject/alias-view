//! Whether the machine runs on battery (ALI-3030), so an M1's player can scale the picture
//! more cheaply then. UPower's `OnBattery` on the system bus, read once and then followed on
//! zbus's thread: a change is sent to the loop and wakes it, as MPRIS's requests do. Nothing
//! is polled. Without a system bus or UPower nothing is ever sent, and the player stays as
//! on mains.

use std::sync::mpsc::{Receiver, channel};

/// Starts watching. The receiver gets the state once, then each change.
pub fn spawn() -> Receiver<bool> {
    let (tx, rx) = channel();
    let _ = std::thread::Builder::new().name("alias-view-power".into()).spawn(move || {
        let Ok(conn) = zbus::blocking::Connection::system() else { return };
        let Ok(upower) = zbus::blocking::Proxy::new(&conn, "org.freedesktop.UPower", "/org/freedesktop/UPower", "org.freedesktop.UPower") else { return };
        // Subscribed before the first read, so a change between the two isn't missed.
        let changes = upower.receive_property_changed::<bool>("OnBattery");
        let Ok(now) = upower.get_property::<bool>("OnBattery") else { return };
        if tx.send(now).is_err() {
            return;
        }
        crate::wake::wake();
        for change in changes {
            let Ok(now) = change.get() else { continue };
            if tx.send(now).is_err() {
                return;
            }
            crate::wake::wake();
        }
    });
    rx
}
