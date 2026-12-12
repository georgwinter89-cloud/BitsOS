//! The data bitscomp keeps for each Wayland client: its compositor state, the socket watch of the epoll
//! workaround, the pid and start time of its process, and the line it leaves when it is dropped.

use std::sync::atomic::{AtomicBool, Ordering};

use smithay::reexports::wayland_server::backend::{ClientData, ClientId, DisconnectReason};
use smithay::wayland::compositor::CompositorClientState;

use crate::clients;

#[derive(Default)]
pub struct ClientState {
    pub compositor_state: CompositorClientState,
    /// The socket duplicate of the epoll workaround (`clients`), shut down when the display drops the client.
    pub watch: Option<clients::Watch>,
    /// SO_PEERCRED's pid at accept (0: unknown).
    pub pid: i32,
    /// That pid's start time at accept (/proc/PID/stat field 22), so `ending` never signals a reused pid.
    pub start: Option<u64>,
    /// bitscomp dropped it on purpose (`ending`), so its end is no surprise worth a line.
    pub ended_by_us: AtomicBool,
}

/// B4: what bitscomp queues for one client that does not read. wayland-backend 0.3.17's rs server writes with
/// MSG_DONTWAIT|MSG_NOSIGNAL (rs/socket.rs send_msg) and keeps the rest in a per-client buffer of at most this
/// many bytes (rs/mod.rs DEFAULT_MAX_BUFFER_SIZE, as libwayland's default); a message that finds it full drops
/// the client (rs/server_impl/client.rs: write_message error -> kill). On top of the socket's own send buffer
/// (SO_SNDBUF, about 208 KiB on Linux and V2). Changing it needs wayland-server's `libwayland_1_23` feature,
/// which pulls in wayland-sys: not worth it, since a hung client gets almost nothing (no frame callbacks,
/// input or configures), so this only ends a client that stops reading while it is still being sent to.
pub const CLIENT_QUEUE_BYTES: usize = 4096;

impl ClientData for ClientState {
    fn initialized(&self, _client_id: ClientId) {}
    fn disconnected(&self, _client_id: ClientId, reason: DisconnectReason) {
        if let Some(w) = &self.watch {
            // B6: a drop the client did not cause by closing its socket.
            if !self.ended_by_us.load(Ordering::Relaxed) {
                match &reason {
                    DisconnectReason::ProtocolError(e) => {
                        eprintln!("bitscomp: client pid {} dropped: protocol error {} on {}: {}", self.pid, e.code, e.object_interface, e.message)
                    }
                    DisconnectReason::ConnectionClosed if !clients::peer_closed(w) => eprintln!(
                        "bitscomp: client pid {} dropped: its output queue ({} KiB) overflowed (it does not read its socket) or it sent a malformed request",
                        self.pid,
                        CLIENT_QUEUE_BYTES / 1024
                    ),
                    DisconnectReason::ConnectionClosed => {}
                }
            }
            clients::hang_up(w);
        }
    }
}
