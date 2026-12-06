//! Dedicated adjacent-launch Analytics read stream. Never mounted as an HTTP
//! or MCP route and never accepts any path, SQL, write, or arbitrary profile.
use super::{Session, browse_bootstrap::PeerLease};
use relai_analytics_private_child::{OrderedMonthBatch, Reader};
use relai_rust::normal_config::OwnedDefaultStorage;
use std::{
    fs::File,
    io,
    num::NonZeroU64,
    os::unix::net::UnixStream,
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};
use tokio::{net::UnixStream as AsyncStream, sync::oneshot};

pub(super) const FLAG: &str = "--private-analytics-read-fd";
const MAX: usize = 768 * 1024;
const MAX_BATCH: usize = 3 * 1024 * 1024;
const MONTHS: usize = 8;
const IO: Duration = Duration::from_secs(2);

fn invalid() -> io::Error {
    io::Error::other("Local Analytics unavailable.")
}

// Keep executable reads and hashing off normal service startup. The first
// authenticated, owner-scoped data read initializes this once off the loopback
// worker. A missing or wrong role remains unavailable for this process.
struct Deferred<T>(OnceLock<Option<T>>);
impl<T> Deferred<T> {
    fn new() -> Self {
        Self(OnceLock::new())
    }
    fn get(&self, verify: impl FnOnce() -> Option<T>) -> Option<&T> {
        self.0.get_or_init(verify).as_ref()
    }
}
struct Source {
    store: OwnedDefaultStorage,
    lease: PeerLease,
    reader: Deferred<Reader>,
}
fn owns(lease: &PeerLease, session: &Mutex<Session>) -> bool {
    session
        .lock()
        .ok()
        .is_some_and(|s| lease.owns_setup_session(Instant::now(), s.cookie))
}
pub(crate) struct Peer(UnixStream);
impl Peer {
    /// Fresh exec adopter has already checked idle, distinct unnamed stream,
    /// parent executable identity/credentials and restored CLOEXEC.
    pub(super) fn from_validated(s: UnixStream) -> Self {
        Self(s)
    }
    pub(super) fn start(
        self,
        scope: Option<(OwnedDefaultStorage, PeerLease)>,
        session: Arc<Mutex<Session>>,
    ) -> io::Result<Owner> {
        let socket = AsyncStream::from_std(self.0)?;
        let source = scope.map(|(store, lease)| {
            Arc::new(Source {
                store,
                lease,
                reader: Deferred::new(),
            })
        });
        let (stop, retire) = oneshot::channel();
        let task = tokio::spawn(async move {
            tokio::select! {biased; _=retire=>{}, _=run(socket,source,session)=>{}}
        });
        Ok(Owner { stop, task })
    }
}
fn pinned_reader() -> Option<Reader> {
    use std::os::unix::fs::OpenOptionsExt;
    let text = option_env!("RELAI_PINNED_ANALYTICS_READER_SHA256")?;
    if text.len() != 64
        || !text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return None;
    }
    let mut pin = [0u8; 32];
    for i in 0..32 {
        pin[i] = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).ok()?;
    }
    let owned = std::env::current_exe().ok()?;
    let directory = File::options()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(owned.parent()?)
        .ok()?;
    Reader::verify(&directory, pin).ok()
}
pub(crate) struct Owner {
    stop: oneshot::Sender<()>,
    task: tokio::task::JoinHandle<()>,
}
impl Owner {
    pub(super) async fn retire(self) {
        let _ = self.stop.send(());
        let _ = self.task.await;
    }
}
struct Query {
    id: NonZeroU64,
    month: String,
}
impl Query {
    fn parse(b: [u8; 19], last: u64) -> io::Result<Self> {
        if &b[..4] != b"RAN1"
            || b[16] != b'-'
            || !b[12..16].iter().chain(&b[17..]).all(u8::is_ascii_digit)
        {
            return Err(invalid());
        }
        let id = NonZeroU64::new(u64::from_be_bytes(b[4..12].try_into().unwrap()))
            .filter(|i| i.get() > last)
            .ok_or_else(invalid)?;
        let month = String::from_utf8(b[12..].to_vec()).map_err(|_| invalid())?;
        let year = month[..4].parse::<u16>().map_err(|_| invalid())?;
        let m = month[5..].parse::<u8>().map_err(|_| invalid())?;
        if !(1..=9999).contains(&year) || !(1..=12).contains(&m) {
            return Err(invalid());
        }
        Ok(Self { id, month })
    }
    fn header(&self, body: Option<&str>) -> [u8; 24] {
        let mut out = [0u8; 24];
        out[..4].copy_from_slice(b"RAN2");
        out[4..12].copy_from_slice(&self.id.get().to_be_bytes());
        out[12..19].copy_from_slice(self.month.as_bytes());
        if let Some(body) = body {
            out[19] = 1;
            out[20..].copy_from_slice(&(body.len() as u32).to_be_bytes());
        }
        out
    }
}
enum Request {
    One(Query),
    Many { id: NonZeroU64, months: Vec<String> },
}
fn parse_month(value: &[u8]) -> io::Result<String> {
    if value.len() != 7
        || value[4] != b'-'
        || !value[..4].iter().chain(&value[5..]).all(u8::is_ascii_digit)
    {
        return Err(invalid());
    }
    let month = std::str::from_utf8(value).map_err(|_| invalid())?;
    let y = month[..4].parse::<u16>().map_err(|_| invalid())?;
    let m = month[5..].parse::<u8>().map_err(|_| invalid())?;
    if y == 0 || !(1..=12).contains(&m) {
        return Err(invalid());
    }
    Ok(month.into())
}
impl Request {
    fn id(&self) -> NonZeroU64 {
        match self {
            Self::One(q) => q.id,
            Self::Many { id, .. } => *id,
        }
    }
    fn cap(&self) -> usize {
        match self {
            Self::One(_) => MAX,
            Self::Many { .. } => MAX_BATCH,
        }
    }
    async fn receive(socket: &AsyncStream, last: u64) -> io::Result<Self> {
        let mut prefix = [0; 12];
        recv(socket, &mut prefix).await?;
        let id = NonZeroU64::new(u64::from_be_bytes(prefix[4..].try_into().unwrap()))
            .filter(|id| id.get() > last)
            .ok_or_else(invalid)?;
        match &prefix[..4] {
            b"RAN1" => {
                let mut body = [0; 19];
                body[..12].copy_from_slice(&prefix);
                recv(socket, &mut body[12..]).await?;
                Ok(Self::One(Query::parse(body, last)?))
            }
            b"RAN3" => {
                let mut count = [0; 1];
                recv(socket, &mut count).await?;
                let count = usize::from(count[0]);
                if !(1..=MONTHS).contains(&count) {
                    return Err(invalid());
                }
                let mut raw = [0; MONTHS * 7];
                recv(socket, &mut raw[..count * 7]).await?;
                Ok(Self::Many {
                    id,
                    months: parse_batch(&raw[..count * 7])?,
                })
            }
            _ => Err(invalid()),
        }
    }
    fn header(&self, payload: Option<&str>) -> Vec<u8> {
        match self {
            Self::One(q) => q.header(payload).to_vec(),
            Self::Many { id, months } => {
                let mut h = Vec::with_capacity(18 + months.len() * 7);
                h.extend_from_slice(b"RAN4");
                h.extend_from_slice(&id.get().to_be_bytes());
                h.push(months.len() as u8);
                for month in months {
                    h.extend_from_slice(month.as_bytes());
                }
                h.push(u8::from(payload.is_some()));
                h.extend_from_slice(&(payload.map_or(0, str::len) as u32).to_be_bytes());
                h
            }
        }
    }
}
fn parse_batch(raw: &[u8]) -> io::Result<Vec<String>> {
    if raw.is_empty() || raw.len() > MONTHS * 7 || !raw.len().is_multiple_of(7) {
        return Err(invalid());
    }
    let mut out = Vec::new();
    for month in raw.chunks_exact(7) {
        let m = parse_month(month)?;
        if out.contains(&m) {
            return Err(invalid());
        }
        out.push(m);
    }
    Ok(out)
}
fn serialize_batch(batch: OrderedMonthBatch, count: usize) -> io::Result<Option<String>> {
    match batch {
        OrderedMonthBatch::Unavailable => Ok(None),
        OrderedMonthBatch::Complete(rows) => {
            if rows.len() != count || rows.iter().any(|m| m.len() > MAX || m.is_empty()) {
                return Err(invalid());
            }
            let bytes = rows.iter().map(String::len).sum::<usize>() + rows.len() + 1;
            if bytes > MAX_BATCH {
                return Err(invalid());
            }
            Ok(Some(format!("[{}]", rows.join(","))))
        }
    }
}
async fn run(
    socket: AsyncStream,
    source: Option<Arc<Source>>,
    session: Arc<Mutex<Session>>,
) -> io::Result<()> {
    let mut last = 0;
    loop {
        socket.readable().await?;
        let q = tokio::time::timeout(IO, Request::receive(&socket, last)).await??;
        last = q.id().get();
        let projection = if let Some(scope) = source.clone().filter(|s| owns(&s.lease, &session)) {
            let (id, months, batch) = match &q {
                Request::One(q) => (q.id, vec![q.month.clone()], false),
                Request::Many { id, months } => (*id, months.clone(), true),
            };
            let owned_session = Arc::clone(&session);
            tokio::task::spawn_blocking(move || {
                if !owns(&scope.lease, &owned_session) {
                    return Err(invalid());
                }
                let reader = scope.reader.get(pinned_reader).ok_or_else(invalid)?;
                if !owns(&scope.lease, &owned_session) {
                    return Err(invalid());
                }
                scope.store.with_analytics_source(|root, main| {
                    if batch {
                        let keys: Vec<_> = months.iter().map(String::as_str).collect();
                        serialize_batch(reader.read_months(root, main, id, &keys)?, keys.len())
                    } else {
                        reader.read_month(root, main, id, &months[0])
                    }
                })
            })
            .await
            .map_err(|_| invalid())?
            .ok()
            .flatten()
        } else {
            None
        };
        let payload = projection
            .as_deref()
            .filter(|_| source.as_ref().is_some_and(|s| owns(&s.lease, &session)))
            .filter(|s| !s.is_empty() && s.len() <= q.cap());
        let header = q.header(payload);
        tokio::time::timeout(IO, async {
            send(&socket, &header).await?;
            if let Some(p) = payload {
                send(&socket, p.as_bytes()).await?;
            }
            io::Result::Ok(())
        })
        .await??;
    }
}
async fn recv(socket: &AsyncStream, mut rem: &mut [u8]) -> io::Result<()> {
    while !rem.is_empty() {
        socket.readable().await?;
        match socket.try_read(rem) {
            Ok(0) => return Err(invalid()),
            Ok(n) => rem = &mut rem[n..],
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}
async fn send(socket: &AsyncStream, mut rem: &[u8]) -> io::Result<()> {
    while !rem.is_empty() {
        socket.writable().await?;
        match socket.try_write(rem) {
            Ok(0) => return Err(invalid()),
            Ok(n) => rem = &rem[n..],
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reader_verification_is_lazy_and_pinned_once() {
        use std::cell::Cell;
        let calls = Cell::new(0);
        let r = Deferred::new();
        assert_eq!(calls.get(), 0);
        let first = || {
            calls.set(calls.get() + 1);
            Some(7)
        };
        assert_eq!(r.get(first), Some(&7));
        assert_eq!(r.get(|| panic!("do not re-read role")), Some(&7));
        assert_eq!(calls.get(), 1);
        let unavailable = Deferred::<u8>::new();
        assert_eq!(unavailable.get(|| None), None);
        assert_eq!(unavailable.get(|| panic!("do not reopen failed pin")), None);
    }
    #[test]
    fn ordered_batch_is_whole_and_echoes_keys() {
        let months = parse_batch(b"2026-122026-11").unwrap();
        assert_eq!(months, ["2026-12", "2026-11"]);
        for b in [
            b"".as_slice(),
            b"2026-122026-12",
            b"0000-01",
            b"2026/12",
            b"2026-13",
            b"2026-12x",
        ] {
            assert!(parse_batch(b).is_err(), "{b:?}");
        }
        let q = Request::Many {
            id: NonZeroU64::MIN,
            months,
        };
        let h = q.header(None);
        assert_eq!(&h[..4], b"RAN4");
        assert_eq!(&h[12..27], b"\x022026-122026-11");
        assert_eq!(&h[27..], &[0; 5]);
        assert_eq!(
            serialize_batch(OrderedMonthBatch::Unavailable, 2).unwrap(),
            None
        );
        assert!(serialize_batch(OrderedMonthBatch::Complete(vec!["{}".into()]), 2).is_err());
    }
    #[test]
    fn exact_query_no_aliases_or_replay() {
        let mut valid = *b"RAN1\0\0\0\0\0\0\0\x012026-11";
        let q = Query::parse(valid, 0).unwrap();
        assert_eq!(q.month, "2026-11");
        assert_eq!(&q.header(None)[19..], &[0; 5]);
        assert!(Query::parse(valid, 1).is_err());
        for (at, char) in [(0, b'S'), (12, b'a'), (16, b'/'), (17, b'9')] {
            let mut p = valid;
            p[at] = char;
            assert!(Query::parse(p, 0).is_err());
        }
        valid[11] = 0;
        assert!(Query::parse(valid, 0).is_err());
    }
}
