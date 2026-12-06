//! Private prepared worker seam. Not a desktop argument, HTTP route, startup
//! hook or general local service. The launcher supplies these three already
//! owned handles, not public strings, and runs it outside the source writer.
use super::wire::{Request, respond};
use relai_analytics_closed_export::{OwnedSource, produce};
use relai_analytics_summary::read_breakdowns;
use std::{fs::File, io, net::Shutdown, os::unix::net::UnixStream, time::Duration};

pub(super) const IO_LIMIT: Duration = Duration::from_secs(3);
pub(super) fn serve_one(mut inherited: UnixStream, root: File, main: File) -> io::Result<()> {
    inherited.set_read_timeout(Some(IO_LIMIT))?;
    inherited.set_write_timeout(Some(IO_LIMIT))?;
    let turn = Request::read(&mut inherited)?;
    let result = OwnedSource::from_owner(root, main)
        .ok()
        .and_then(|source| produce(&source).ok())
        .and_then(|captured| read_breakdowns(captured.closed_export(), turn.month.text()).ok())
        .map(|snapshot| snapshot.projection);
    respond(&mut inherited, turn, result)?;
    inherited.shutdown(Shutdown::Write)
}

/// Separate additive RAB1/RAB2 path. One admitted capture, one read-many call
/// and one immutable SQLite begin+commit. No loop over read_month or rereads.
pub(super) fn serve_batch(mut owned: UnixStream, root: File, main: File) -> io::Result<()> {
    owned.set_read_timeout(Some(IO_LIMIT))?;
    owned.set_write_timeout(Some(IO_LIMIT))?;
    let selection = super::batch::Selection::read(&mut owned)?;
    let payload = OwnedSource::from_owner(root, main)
        .ok()
        .and_then(|source| produce(&source).ok())
        .and_then(|snapshot| {
            relai_analytics_summary::read_many_breakdowns(
                snapshot.closed_export(),
                &selection.months(),
            )
            .ok()
        })
        .map(|models| models.into_iter().map(|m| m.projection).collect());
    selection.reply(&mut owned, payload)?;
    owned.shutdown(Shutdown::Write)
}
