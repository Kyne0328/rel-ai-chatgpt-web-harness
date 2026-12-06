//! An expanded closed Analytics read model; not an HTTP handler or profile locator.
#![forbid(unsafe_code)]
mod dimensions;
use rusqlite::{Connection, OptionalExtension, Transaction, limits::Limit};
use rustix::fs::{AtFlags, Mode, OFlags, openat, statat};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::{File, Metadata},
    os::unix::fs::{FileExt, MetadataExt},
    time::{Duration, Instant},
};

const DB: &str = "durable-state.sqlite";
const MAX_DB: u64 = 8 * 1024 * 1024;
const MAX_SAFE: i64 = 9_007_199_254_740_991;
const TOTALS: [&str; 11] = [
    "requests",
    "toolCalls",
    "successes",
    "failures",
    "reliabilityCalls",
    "reliableCalls",
    "infrastructureFailures",
    "operationFailures",
    "recoverableFailures",
    "cancellations",
    "executionMs",
];
const TRANSPORT: [&str; 7] = [
    "request_started",
    "request_reached_runtime",
    "request_cancelled",
    "request_interrupted",
    "connection_closed",
    "upstream_5xx",
    "response_delivered",
];
const INTENTS: [&str; 13] = [
    "auto",
    "investigation",
    "bugfix",
    "feature",
    "refactor",
    "migration",
    "cleanup",
    "documentation",
    "performance",
    "review",
    "release",
    "other",
    "untracked",
];
const CATALOG: &str = "3dfc51fa964e426ec22c9307acac321953f5a2a10b9d13c725b904edec3da073";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidMonth,
    Unavailable,
}
type R<T> = Result<T, Error>;
impl From<std::io::Error> for Error {
    fn from(_: std::io::Error) -> Self {
        Self::Unavailable
    }
}
impl From<rusqlite::Error> for Error {
    fn from(_: rusqlite::Error) -> Self {
        Self::Unavailable
    }
}
fn need(b: bool) -> R<()> {
    if b { Ok(()) } else { Err(Error::Unavailable) }
}
#[derive(PartialEq, Eq)]
struct Id(u64, u64, u32, u32, u64, u64, i64, i64, i64, i64);
fn id(m: &Metadata) -> Id {
    Id(
        m.dev(),
        m.ino(),
        m.mode(),
        m.uid(),
        m.nlink(),
        m.size(),
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec(),
    )
}
/// Root/file descriptors and expected digest must originate from the *trusted native
/// producer of a standalone private export*. Never take any of them from IPC/web.
/// A valid hash alone is not proof that a raw copy of an active WAL was complete.
pub struct ClosedExport {
    root: File,
    file: File,
    root_id: Id,
    file_id: Id,
    digest: [u8; 32],
}
impl ClosedExport {
    pub fn admit(root: File, file: File, expected_sha256: [u8; 32]) -> R<Self> {
        let r = root.metadata()?;
        let f = file.metadata()?;
        let uid = rustix::process::geteuid().as_raw();
        need(
            r.is_dir()
                && r.uid() == uid
                && r.mode() & 0o777 == 0o700
                && f.is_file()
                && f.uid() == uid
                && f.mode() & 0o077 == 0
                && f.nlink() == 1
                && (100..=MAX_DB).contains(&f.size()),
        )?;
        let s = Self {
            root,
            file,
            root_id: id(&r),
            file_id: id(&f),
            digest: expected_sha256,
        };
        s.unchanged()?;
        Ok(s)
    }
    fn unchanged(&self) -> R<()> {
        // Fixed names, always relative to the held directory, never a reopened path.
        need(
            id(&self.root.metadata()?) == self.root_id
                && id(&self.file.metadata()?) == self.file_id,
        )?;
        for name in [
            "durable-state.sqlite-wal",
            "durable-state.sqlite-shm",
            "durable-state.sqlite-journal",
        ] {
            need(matches!(
                statat(&self.root, name, AtFlags::SYMLINK_NOFOLLOW),
                Err(rustix::io::Errno::NOENT)
            ))?;
        }
        let sibling = File::from(
            openat(
                &self.root,
                DB,
                OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK,
                Mode::empty(),
            )
            .map_err(|_| Error::Unavailable)?,
        );
        need(id(&sibling.metadata()?) == self.file_id)
    }
    fn open(&self) -> R<Connection> {
        self.unchanged()?;
        // SQLite reads its immutable bounded image. No reopening/adopting a pathname,
        // on-disk pragma, sidecar, schema migration, sqlite_copy or fallback.
        let mut image = vec![0u8; self.file_id.5 as usize];
        self.file.read_exact_at(&mut image, 0)?;
        let hash: [u8; 32] = Sha256::digest(&image).into();
        need(
            hash == self.digest
                && image.starts_with(b"SQLite format 3\0")
                && image[18..20] == [1, 1],
        )?;
        self.unchanged()?;
        let mut db = Connection::open_in_memory()?;
        db.deserialize_read_exact(rusqlite::MAIN_DB, image.as_slice(), image.len(), true)?;
        db.execute_batch(
            "PRAGMA query_only=ON; PRAGMA trusted_schema=OFF; PRAGMA temp_store=MEMORY;",
        )?;
        db.set_limit(Limit::SQLITE_LIMIT_LENGTH, 4 * 1024 * 1024 + 2048)?;
        db.set_limit(Limit::SQLITE_LIMIT_ATTACHED, 0)?;
        let start = Instant::now();
        let mut remaining = 6_000u32;
        db.progress_handler(
            1000,
            Some(move || {
                remaining = remaining.saturating_sub(1);
                remaining == 0 || start.elapsed() > Duration::from_secs(3)
            }),
        );
        Ok(db)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Published,
    Counters,
    Absent,
}
pub struct Snapshot {
    pub source: Source,
    pub projection: Value,
}

fn days(m: &str) -> Option<u32> {
    let s = m.as_bytes();
    if s.len() != 7 || s[4] != b'-' || !s[..4].iter().chain(&s[5..]).all(u8::is_ascii_digit) {
        return None;
    }
    let y: u32 = m[..4].parse().ok()?;
    if y == 0 {
        return None;
    }
    Some(match &m[5..] {
        "01" | "03" | "05" | "07" | "08" | "10" | "12" => 31,
        "04" | "06" | "09" | "11" => 30,
        "02" if y.is_multiple_of(4) && (!y.is_multiple_of(100) || y.is_multiple_of(400)) => 29,
        "02" => 28,
        _ => return None,
    })
}
fn utc_hour(m: &str, last: u32, s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 13
        && s.starts_with(m)
        && b[7] == b'-'
        && b[10] == b'T'
        && b[8..10].iter().chain(&b[11..]).all(u8::is_ascii_digit)
        && s[8..10]
            .parse::<u32>()
            .is_ok_and(|n| (1..=last).contains(&n))
        && s[11..].parse::<u32>().is_ok_and(|n| n <= 23)
}
fn catalog(tx: &Transaction) -> R<()> {
    let mut q = tx.prepare(
        "SELECT type,name,tbl_name,coalesce(sql,'') FROM sqlite_schema ORDER BY name LIMIT 257",
    )?;
    let mut rows = q.query([])?;
    let mut hash = Sha256::new();
    let mut count = 0;
    while let Some(row) = rows.next()? {
        count += 1;
        need(count <= 256)?;
        for i in 0..4 {
            let bytes = row
                .get_ref(i)?
                .as_str()
                .map_err(|_| Error::Unavailable)?
                .as_bytes();
            need(bytes.len() <= 16384)?;
            hash.update((bytes.len() as u64).to_be_bytes());
            hash.update(bytes);
        }
    }
    need(format!("{:x}", hash.finalize()) == CATALOG)?;
    let ok:bool=tx.query_row("SELECT (SELECT count(*) FROM state_meta WHERE (key,value) IN (('schema_version','2'),('extension_schema_version','6'),('local_analytics_legacy_migrated_v1','1')))=3
    AND EXISTS(SELECT 1 FROM state_meta m WHERE m.key='local_analytics_legacy_migrated_v1_outcome' AND length(CAST(value AS BLOB))<=1024 AND json_valid(value)
    AND (SELECT count(*)=2 AND count(DISTINCT key)=2 FROM json_each(m.value) AS x WHERE x.key IN ('version','recoveryRequired')) AND json_type(value,'$.version')='integer' AND json_extract(value,'$.version')=1 AND json_type(value,'$.recoveryRequired')='false')",[],|r|r.get(0))?;
    need(ok)
}
fn zeros(keys: &[&str]) -> Value {
    Value::Object(keys.iter().map(|k| (k.to_string(), json!(0))).collect())
}
fn empty(month: &str) -> Value {
    let mut all = zeros(&TOTALS);
    all["activeDays"] = json!(0);
    json!({"month":month,"totals":all,"transport":zeros(&TRANSPORT),"series":[],"transportSeries":[],"taskIntents":[],"taskIntentSeries":[]})
}
fn scalar_gate(tx: &Transaction, sql: &str, m: &str) -> R<()> {
    need(tx.query_row(sql, [m], |r| r.get::<_, i64>(0))? == 1)
}
fn before(tx: &Transaction, m: &str, source: Source) -> R<()> {
    match source{
    Source::Published=>scalar_gate(tx,"SELECT length(CAST(payload AS BLOB))<=4194304 AND json_valid(payload) AND json_type(payload)='object'
      AND json_extract(payload,'$.schemaVersion')=5 AND json_type(payload,'$.schemaVersion')='integer' AND json_extract(payload,'$.month')=?1
      AND (SELECT count(*)=6 AND count(DISTINCT key)=6 FROM json_each(payload) WHERE key IN ('schemaVersion','month','totals','transport','hours','taskIntents'))
      AND json_type(payload,'$.totals')='object' AND json_type(payload,'$.transport')='object'
      AND json_type(payload,'$.hours')='array' AND json_array_length(payload,'$.hours')<=744
      AND json_type(payload,'$.taskIntents')='array' AND json_array_length(payload,'$.taskIntents')<=32
      AND NOT EXISTS(SELECT 1 FROM json_each(payload,'$.hours') a WHERE a.type<>'object' OR
      (SELECT count(*)<>3 OR count(DISTINCT key)<>3 FROM json_each(a.value) WHERE key IN ('hour','transport','taskIntents'))
      OR json_type(a.value,'$.hour') IS NOT 'text' OR json_type(a.value,'$.transport') IS NOT 'object'
      OR json_type(a.value,'$.taskIntents') IS NOT 'array' OR json_array_length(a.value,'$.taskIntents')>32)
      FROM analytics_months WHERE month=?1",m)?,
    Source::Counters=>{
      scalar_gate(tx,"SELECT count(*) BETWEEN 1 AND 16384 AND max(length(CAST(payload AS BLOB)))<=16384 AND sum(length(CAST(payload AS BLOB)))<=4194304
        AND count(DISTINCT bucket)<=745 AND count(*) FILTER(WHERE bucket='' AND kind IN('totals','transport') AND dimension_key='')=2
        FROM analytics_counter_rows WHERE month=?1",m)?;
      scalar_gate(tx,"SELECT NOT EXISTS(SELECT 1 FROM analytics_counter_rows WHERE month=?1 AND (NOT json_valid(payload) OR json_type(payload)<>'object'
        OR kind NOT IN('totals','transport','performance','tool','workspace','workspaceTool','activityMatrix','workspaceActivityMatrix','taskIntent','workspaceTaskIntent','failureCategory','workspaceFailureCategory')
        OR (kind IN('totals','transport','performance') AND dimension_key<>'')
        OR (kind='taskIntent' AND dimension_key IS NOT json_extract(payload,'$.intent'))
        OR (kind='totals' AND (SELECT count(*) FROM json_each(payload))<>11)
        OR (kind='transport' AND (SELECT count(*) FROM json_each(payload))<>7)
      ))",m)?;
    },
    _=>return Err(Error::Unavailable)
    }
    Ok(())
}
// These statements project only keys and values needed for the selected DTO.
// Hour is withheld unless it has one UTC-like shape; Rust then validates the calendar.
const CLEAN:&str="WITH root(p) AS MATERIALIZED(SELECT payload FROM analytics_months WHERE month=?1),
 bands(n,h,t,r,a) AS MATERIALIZED(
   SELECT -1,'',json_extract(p,'$.totals'),json_extract(p,'$.transport'),json_extract(p,'$.taskIntents') FROM root
   UNION ALL SELECT x.key,json_extract(x.value,'$.hour'),x.value,json_extract(x.value,'$.transport'),json_extract(x.value,'$.taskIntents') FROM root,json_each(p,'$.hours')x)";
const DIRTY:&str="WITH hrs(h) AS MATERIALIZED(SELECT DISTINCT bucket FROM analytics_counter_rows WHERE month=?1),
 bands(n,h,t,r,a) AS MATERIALIZED(
 SELECT row_number() OVER(ORDER BY h)-2,h,
 (SELECT payload FROM analytics_counter_rows WHERE month=?1 AND bucket=h AND kind='totals' AND dimension_key=''),
 (SELECT payload FROM analytics_counter_rows WHERE month=?1 AND bucket=h AND kind='transport' AND dimension_key=''),
 (SELECT json_group_array(json(payload) ORDER BY dimension_key) FROM analytics_counter_rows WHERE month=?1 AND bucket=h AND kind='taskIntent')
 FROM hrs)";
const HOUR: &str = "CASE WHEN h='' AND n=-1 THEN '' WHEN length(CAST(h AS BLOB))=13 AND h GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]' THEN h ELSE NULL END";
fn keys(k: &[&str]) -> String {
    k.iter()
        .map(|s| format!("'{s}'"))
        .collect::<Vec<_>>()
        .join(",")
}
fn gate_obj(obj: &str, k: &[&str]) -> String {
    let keys = keys(k);
    let n = k.len();
    format!(
        "({obj} IS NULL OR (SELECT count(*)={n} AND count(DISTINCT key)={n} AND count(*) FILTER(WHERE type='integer' AND atom BETWEEN 0 AND {MAX_SAFE})={n} FROM json_each({obj}) WHERE key IN ({keys})))"
    )
}
fn nums(obj: &str, k: &[&str]) -> String {
    k.iter().map(|s|format!("CASE WHEN {obj} IS NULL THEN 0 WHEN json_type({obj},'$.{s}')='integer' THEN json_extract({obj},'$.{s}') END")).collect::<Vec<_>>().join(",")
}
fn project(tx: &Transaction, m: &str, days: u32, source: Source) -> R<Value> {
    before(tx, m, source)?;
    let bands = if source == Source::Counters {
        DIRTY
    } else {
        CLEAN
    };
    let mut out = empty(m);
    let (mut hs, mut rs, mut ts, mut ms) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut hours = HashSet::new();
    let mut active = HashSet::new();
    let q = format!(
        "{bands} SELECT n,{HOUR},{},{},{},{} FROM bands ORDER BY n LIMIT 746",
        gate_obj("t", &TOTALS),
        gate_obj("r", &TRANSPORT),
        nums("t", &TOTALS),
        nums("r", &TRANSPORT)
    );
    let mut stmt = tx.prepare(&q)?;
    let mut rows = stmt.query([m])?;
    let mut index = -1;
    while let Some(row) = rows.next()? {
        let n: i64 = row.get(0)?;
        let h: String = row.get(1)?;
        need(n == index && n < 744 && row.get::<_, bool>(2)? && row.get::<_, bool>(3)?)?;
        need(if n < 0 {
            h.is_empty()
        } else {
            utc_hour(m, days, &h) && hours.insert(h.clone())
        })?;
        index += 1;
        let mut t = json!({});
        let mut r = json!({});
        for (i, k) in TOTALS.iter().chain(TRANSPORT.iter()).enumerate() {
            let v: i64 = row.get(4 + i)?;
            need((0..=MAX_SAFE).contains(&v))?;
            if i < TOTALS.len() {
                t[k] = json!(v)
            } else {
                r[k] = json!(v)
            }
        }
        if n < 0 {
            out["totals"] = t;
            out["transport"] = r;
        } else {
            active.insert(h[..10].to_string());
            t["hour"] = json!(h);
            r["hour"] = json!(h);
            hs.push(t);
            rs.push(r);
        }
    }
    need(index >= 0)?;
    let intents = keys(&INTENTS);
    let q=format!("{bands} SELECT n,{HOUR},CASE WHEN json_type(x.value,'$.intent')='text' AND json_extract(x.value,'$.intent') IN ({intents}) THEN json_extract(x.value,'$.intent') END,
    CASE WHEN json_type(x.value,'$.tasks')='integer' THEN json_extract(x.value,'$.tasks') END,
    (SELECT count(*)=2 AND count(DISTINCT key)=2 FROM json_each(x.value) WHERE key IN('intent','tasks')),json_array_length(a)
    FROM bands,json_each(a)x ORDER BY n,x.key LIMIT 9686");
    let mut stmt = tx.prepare(&q)?;
    let mut rows = stmt.query([m])?;
    let mut seen = HashSet::new();
    while let Some(row) = rows.next()? {
        let n: i64 = row.get(0)?;
        let h: String = row.get(1)?;
        let i: String = row.get(2)?;
        let v: i64 = row.get(3)?;
        need(
            row.get::<_, bool>(4)?
                && row.get::<_, i64>(5)? <= 13
                && (1..=MAX_SAFE).contains(&v)
                && INTENTS.contains(&i.as_str())
                && seen.insert((n, i.clone()))
                && seen.len() <= 13 * 745,
        )?;
        let mut task = json!({"intent":i,"tasks":v});
        if n < 0 {
            need(h.is_empty())?;
            ms.push(task)
        } else {
            need(hours.contains(&h))?;
            task["hour"] = json!(h);
            ts.push(task);
        }
    }
    out["totals"]["activeDays"] = json!(active.len());
    out["series"] = hs.into();
    out["transportSeries"] = rs.into();
    out["taskIntents"] = ms.into();
    out["taskIntentSeries"] = ts.into();
    Ok(out)
}
fn project_month(tx: &Transaction<'_>, month: &str, last: u32, expanded: bool) -> R<Snapshot> {
    let published: Option<i64> = tx
        .query_row(
            "SELECT updated_at_ms FROM analytics_months WHERE month=?1",
            [month],
            |r| r.get(0),
        )
        .optional()?;
    let track: Option<(i64, i64)> = tx
        .query_row(
            "SELECT source_updated_at_ms,dirty FROM analytics_counter_state WHERE month=?1",
            [month],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    need(
        published.is_none_or(|v| (1..=MAX_SAFE).contains(&v))
            && track.is_none_or(|(v, d)| (0..=MAX_SAFE).contains(&v) && matches!(d, 0 | 1)),
    )?;
    let source = match (track, published) {
        (Some((stamp, 1)), p) if stamp == p.unwrap_or(0) => Source::Counters,
        (_, Some(_)) => Source::Published,
        (None, None) => {
            scalar_gate(
                tx,
                "SELECT NOT EXISTS(SELECT 1 FROM analytics_counter_rows WHERE month=?1)",
                month,
            )?;
            Source::Absent
        }
        _ => return Err(Error::Unavailable),
    };
    let mut projection = if source == Source::Absent {
        empty(month)
    } else {
        project(tx, month, last, source)?
    };
    if expanded {
        if source == Source::Absent {
            dimensions::init(&mut projection);
        } else {
            dimensions::project(tx, month, source, &mut projection)?;
        }
    }
    Ok(Snapshot { source, projection })
}

/// Each selection shares one held image, catalog check, budget and SQLite
/// transaction. No partial receipts or current-month zero fallback on error.
fn read_batch(export: &ClosedExport, months: &[String], expanded: bool) -> R<Vec<Snapshot>> {
    if months.is_empty() || months.len() > 8 {
        return Err(Error::InvalidMonth);
    }
    let mut order = Vec::with_capacity(months.len());
    let mut seen = HashSet::new();
    for month in months {
        if !seen.insert(month.as_str()) {
            return Err(Error::InvalidMonth);
        }
        order.push((month.as_str(), days(month).ok_or(Error::InvalidMonth)?));
    }
    let mut db = export.open()?;
    let tx = db.transaction()?;
    catalog(&tx)?;
    let selected = order
        .into_iter()
        .map(|(month, last)| project_month(&tx, month, last, expanded))
        .collect::<R<Vec<_>>>()?;
    tx.commit()?;
    export.unchanged()?;
    Ok(selected)
}
/// Legacy scalar/Work types DTO, unchanged from the separate summary project.
pub fn read_many(export: &ClosedExport, months: &[String]) -> R<Vec<Snapshot>> {
    read_batch(export, months, false)
}
/// Genuine all-project aggregate dimensions (not a complete native Usage DTO).
/// Shares source, ownership and SQLite transaction across the monthly result.
pub fn read_many_breakdowns(export: &ClosedExport, months: &[String]) -> R<Vec<Snapshot>> {
    read_batch(export, months, true)
}
pub fn read_breakdowns(export: &ClosedExport, month: &str) -> R<Snapshot> {
    read_many_breakdowns(export, &[month.to_owned()])?
        .pop()
        .ok_or(Error::Unavailable)
}
pub fn read(export: &ClosedExport, month: &str) -> R<Snapshot> {
    read_many(export, &[month.to_owned()])?
        .pop()
        .ok_or(Error::Unavailable)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn month_and_hour() {
        for m in ["2026-1", "0000-01", "2026-13", "🌒-11", " 2026-11"] {
            assert_eq!(days(m), None);
        }
        assert_eq!(days("2000-02"), Some(29));
        assert_eq!(days("1900-02"), Some(28));
        assert!(utc_hour("2000-02", 29, "2000-02-29T23"));
        assert!(!utc_hour("2000-02", 29, "2000-02-30T00"));
    }
}
