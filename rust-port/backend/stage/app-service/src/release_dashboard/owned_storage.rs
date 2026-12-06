//! Private owned-desktop attestation. Never registered with the HTTP router.
//! It conveys no paths, active-work IDs, file sizes, or config contents.
use relai_rust::normal_config::OwnedDefaultStorage;
use std::{io, os::unix::net::UnixStream, time::Duration};
use tokio::net::UnixStream as AsyncStream;
use tokio::sync::oneshot;

pub(super) const FLAG: &str = "--private-storage-snapshot-fd";
const REQUEST: [u8; 4] = *b"RLS1";
const FRAME: usize = 60;

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "Invalid private storage descriptor.",
    )
}

pub(crate) struct Peer(UnixStream);
impl Peer {
    /// Only the integrated adjacent-launch adopter supplies an owned,
    /// nonblocking, unnamed stream. Never adopt raw fds here.
    pub(super) fn from_validated(socket: UnixStream) -> Self {
        Self(socket)
    }
}

/// A positive proof for this *process' current* admitted topology, not a
/// reading from V10 or from durable task rows. This service can receive no
/// task-producing request, run no task worker and admit no MCP runtime in
/// this mode. Any mounted/potentially active lane gets no attestation.
#[derive(Clone, Copy)]
pub(crate) struct DashboardOnly;
impl DashboardOnly {
    pub(crate) fn admit(managed: bool, installed: bool, other_lanes: bool) -> Option<Self> {
        (managed && installed && !other_lanes).then_some(Self)
    }
    fn active_task_count(self) -> u64 {
        // This closed role has no task producer. Do not extend to an
        // admitted task runtime without reading that owner's actual registry.
        0
    }
}

pub(crate) struct Owner {
    stop: oneshot::Sender<()>,
    worker: tokio::task::JoinHandle<()>,
}
impl Owner {
    pub(crate) async fn retire(self) {
        let _ = self.stop.send(());
        let _ = self.worker.await;
    }
}
impl Peer {
    pub(crate) fn start(
        self,
        scope: Option<(DashboardOnly, OwnedDefaultStorage)>,
    ) -> io::Result<Owner> {
        let mut socket = AsyncStream::from_std(self.0)?;
        let (stop, closed) = oneshot::channel();
        let worker = tokio::spawn(async move {
            tokio::select! {biased;
                _ = closed => {},
                _ = serve(&mut socket,scope) => {},
            }
        });
        Ok(Owner { stop, worker })
    }
}

async fn serve(socket: &mut AsyncStream, scope: Option<(DashboardOnly, OwnedDefaultStorage)>) {
    // Keep idle until explicit reading; while a partial unsolicited frame is
    // in progress, one short deadline bounds the remainder. No resync.
    loop {
        let mut req = [0; 4];
        if socket.readable().await.is_err() {
            return;
        }
        if !matches!(
            tokio::time::timeout(Duration::from_secs(1), transfer(socket, &mut req)).await,
            Ok(Ok(()))
        ) {
            return;
        }
        if req != REQUEST {
            return;
        }
        let result = scope
            .as_ref()
            .and_then(|(role, layout)| layout.observe().ok().map(|s| (*role, s)));
        let mut out = [0u8; FRAME];
        out[..4].copy_from_slice(b"RLS0");
        if let Some((role, s)) = result {
            out[..4].copy_from_slice(b"RLS2");
            out[4..12].copy_from_slice(&s.state_dev.to_le_bytes());
            out[12..20].copy_from_slice(&s.state_ino.to_le_bytes());
            out[20..28].copy_from_slice(&role.active_task_count().to_le_bytes());
            out[28..60].copy_from_slice(&s.config_revision);
        }
        if !matches!(
            tokio::time::timeout(Duration::from_secs(1), send(socket, &out)).await,
            Ok(Ok(()))
        ) {
            return;
        }
    }
}
async fn transfer(socket: &mut AsyncStream, mut out: &mut [u8]) -> io::Result<()> {
    while !out.is_empty() {
        socket.readable().await?;
        match socket.try_read(out) {
            Ok(0) => return Err(invalid()),
            Ok(n) => out = &mut out[n..],
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}
async fn send(socket: &mut AsyncStream, mut frame: &[u8]) -> io::Result<()> {
    while !frame.is_empty() {
        socket.writable().await?;
        match socket.try_write(frame) {
            Ok(0) => return Err(invalid()),
            Ok(n) => frame = &frame[n..],
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}
