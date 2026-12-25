//! Fresh staging schema and inactive epoch, shared with stock migrations and guards.
//! No publishing, enrollment, settlement readiness, or existing-state migration.
use super::*;
use serde_json::Value;
use sha2::{Digest, Sha256};

pub(super) const STAGE: &str = "unpublished-work-v2.sqlite";
const SCHEMA: &[u8] = include_bytes!("../../../schema/workStateMigrationSchema.json");
const SHA: &str = "5451b48f87f9c8af7d88f2dbb0eaf36c6c6443af7a2a7329fde05079715b0168";

pub(super) const GUARD_SCHEMA_SHA: &str =
    "3506c0d51b0f0c445d39f896171295470637746d43f84635a3359cb15d42b444";
const GUARD_SCHEMA: &[u8] = include_bytes!("../../../schema/workWriterEpochSchema.json");
// Measurement of the complete guarded stock catalog, including all auto-index
// rows. The migration and guard assets above, not a catalog dump, create it.
const STOCK_CATALOG_SHA: &str = "0a6e99d7a48eb677262ac4d5891a1a8e905af35976f4248fa72f37a5b6a6939c";

pub(super) fn configure_connection(db: &Connection) -> Result<()> {
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL")
        .map_err(sql_error)
}

fn fresh_epoch(id: &Identity) -> Result<String> {
    use windows_sys::Win32::Security::Cryptography::{
        BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
    };
    let mut uuid = [0_u8; 16];
    // SAFETY: uuid is valid writable storage; the system-preferred RNG does
    // not take an algorithm handle. Failure cannot produce a generation.
    if unsafe {
        BCryptGenRandom(
            null_mut(),
            uuid.as_mut_ptr(),
            uuid.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    } != 0
    {
        return Err(UNAVAILABLE);
    }
    uuid[6] = (uuid[6] & 0x0f) | 0x40;
    uuid[8] = (uuid[8] & 0x3f) | 0x80;
    let hex: String = uuid.iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(format!(
        "2:{}-{}-{}-{}-{}:{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..],
        epoch_file_identity(id)
    ))
}

/// Evidence for one still-private file. It is not writer membership or
/// permission to publish and never leaves the setup owner/fixture.
pub(super) struct SealedFreshStage {
    pub(super) id: Identity,
    pub(super) epoch: String,
    guards: GuardSchema,
}

impl SealedFreshStage {
    pub(super) fn verify_catalog(&self, db: &Connection) -> Result<()> {
        self.guards.matches(db, &self.epoch)
    }
}

struct GuardSchema {
    epoch_key: String,
    member_prefix: String,
    triggers: Vec<(String, String)>,
}

impl GuardSchema {
    fn stock() -> Result<Self> {
        if format!("{:x}", Sha256::digest(GUARD_SCHEMA)) != GUARD_SCHEMA_SHA {
            return Err(UNAVAILABLE);
        }
        let schema: Value = serde_json::from_slice(GUARD_SCHEMA).map_err(|_| UNAVAILABLE)?;
        let triggers = schema["triggers"].as_array().ok_or(UNAVAILABLE)?;
        if triggers.len() != 21 {
            return Err(UNAVAILABLE);
        }
        let ddl = triggers
            .iter()
            .map(|row| {
                Ok((
                    row["name"].as_str().ok_or(UNAVAILABLE)?.to_owned(),
                    row["ddl"].as_str().ok_or(UNAVAILABLE)?.to_owned(),
                ))
            })
            .collect::<Result<_>>()?;
        Ok(Self {
            epoch_key: schema["epochKey"].as_str().ok_or(UNAVAILABLE)?.to_owned(),
            member_prefix: schema["memberPrefix"]
                .as_str()
                .ok_or(UNAVAILABLE)?
                .to_owned(),
            triggers: ddl,
        })
    }

    fn matches(&self, db: &Connection, expected_epoch: &str) -> Result<()> {
        let mut catalog = db
            .prepare(
                "SELECT type,name,tbl_name,sql FROM main.sqlite_schema ORDER BY name,type LIMIT 90",
            )
            .map_err(|_| UNAVAILABLE)?;
        let rows = catalog
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                ))
            })
            .map_err(|_| UNAVAILABLE)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|_| UNAVAILABLE)?;
        let contents = serde_json::to_vec(&rows).map_err(|_| UNAVAILABLE)?;
        if format!("{:x}", Sha256::digest(contents)) != STOCK_CATALOG_SHA {
            return Err(UNAVAILABLE);
        }
        let mut metadata = db
            .prepare("SELECT key,value FROM main.state_meta ORDER BY key LIMIT 6")
            .map_err(|_| UNAVAILABLE)?;
        let observed = metadata
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|_| UNAVAILABLE)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|_| UNAVAILABLE)?;
        let expected = [
            ("extension_schema_version", "6"),
            ("schema_version", "2"),
            ("task_history_clear_revision_v1", "0"),
            ("task_history_event_index_v1", "1"),
            (self.epoch_key.as_str(), expected_epoch),
        ]
        .map(|(key, value)| (key.to_owned(), value.to_owned()));
        if observed != expected
            || observed
                .iter()
                .any(|(key, _)| key.starts_with(&self.member_prefix))
        {
            return Err(UNAVAILABLE);
        }
        let number = |query| {
            db.query_row(query, [], |row| row.get::<_, i64>(0))
                .map_err(|_| UNAVAILABLE)
        };
        let usage = |kind| {
            db.query_row(
                "SELECT bytes FROM task_history_storage_usage WHERE kind=?1",
                [kind],
                |row| row.get::<_, i64>(0),
            )
            .map_err(|_| UNAVAILABLE)
        };
        if number("SELECT count(*) FROM task_history")? != 0
            || number("SELECT count(*) FROM work_read_handoff_leases_v1")? != 0
            || number("SELECT count(*) FROM task_history_storage_usage")? != 2
            || usage("history")? != 0
            || usage("events")? != 0
            || number("PRAGMA main.page_size")? != 4096
            || number("PRAGMA foreign_keys")? != 1
            || number("PRAGMA trusted_schema")? != 0
            || number("PRAGMA main.synchronous")? != 2
            || db
                .query_row("PRAGMA main.journal_mode", [], |row| {
                    row.get::<_, String>(0)
                })
                .map_err(|_| UNAVAILABLE)?
                != "delete"
        {
            return Err(UNAVAILABLE);
        }
        Ok(())
    }
}

fn sql(value: &Value) -> Result<String> {
    value
        .as_array()
        .ok_or(UNAVAILABLE)?
        .iter()
        .map(|line| line.as_str().ok_or(UNAVAILABLE))
        .collect::<Result<Vec<_>>>()
        .map(|lines| lines.join("\n"))
}

pub(super) fn exact_stage_names(state: &Path) -> Result<()> {
    let mut lock = false;
    let mut stage = false;
    for entry in fs::read_dir(state).map_err(|_| UNAVAILABLE)? {
        let name = entry.map_err(|_| UNAVAILABLE)?.file_name();
        if !lock && name == SLOT {
            lock = true;
        } else if !stage && name == STAGE {
            stage = true;
        } else {
            return Err(UNAVAILABLE);
        }
    }
    if !lock || !stage {
        return Err(UNAVAILABLE);
    }
    Ok(())
}

impl WorkWriterLifetime<'_> {
    /// Stage the stock fresh schema on the owner's existing connection to the
    /// exact, empty private stage file, while the producer exclusion is held.
    /// The sealed epoch is inactive: no member, callback, or readiness is
    /// created. Do not reuse on an existing state profile.
    pub(super) fn initialize_fresh_stage_schema(
        &self,
        db: &mut Connection,
    ) -> Result<SealedFreshStage> {
        if !matches!(self.mode, Mode::Exclusion) || !db.is_autocommit() {
            return Err(UNAVAILABLE);
        }
        self.verify()?;
        exact_stage_names(self.state)?;
        let stage = Slot::open(self.state, STAGE, self.directory_id.0).map_err(|_| UNAVAILABLE)?;
        let verify_stage = |db: &Connection| -> Result<()> {
            self.verify()?;
            if sqlite_main_identity(db).map_err(|_| UNAVAILABLE)? != stage.identity
                || identity(stage.file.as_raw_handle(), false).map_err(|_| UNAVAILABLE)?
                    != stage.identity
                || Slot::open(self.state, STAGE, self.directory_id.0)
                    .map_err(|_| UNAVAILABLE)?
                    .identity
                    != stage.identity
            {
                return Err(UNAVAILABLE);
            }
            Ok(())
        };
        verify_stage(db)?;
        if stage.file.metadata().map_err(|_| UNAVAILABLE)?.len() != 0
            || db.is_readonly("main").map_err(|_| UNAVAILABLE)?
            || format!("{:x}", Sha256::digest(SCHEMA)) != SHA
        {
            return Err(UNAVAILABLE);
        }
        let schema: Value = serde_json::from_slice(SCHEMA).map_err(|_| UNAVAILABLE)?;
        // Derive every identity byte from the verified actual VFS handle, not
        // a path, input epoch, or an unrelated file's OS identity.
        let id = sqlite_main_identity(db).map_err(|_| UNAVAILABLE)?;
        if id != stage.identity {
            return Err(UNAVAILABLE);
        }
        let sealed = SealedFreshStage {
            epoch: fresh_epoch(&id)?,
            id,
            guards: GuardSchema::stock()?,
        };
        configure_connection(db)?;
        let tx = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|_| UNAVAILABLE)?;
        let number = |statement: &str| {
            tx.query_row(statement, [], |row| row.get::<_, i64>(0))
                .map_err(|_| UNAVAILABLE)
        };
        if number("SELECT count(*) FROM main.sqlite_schema")? != 0
            || number("SELECT count(*) FROM temp.sqlite_schema")? != 0
            || number(
                "SELECT count(*) FROM pragma_database_list WHERE name NOT IN ('main','temp')",
            )? != 0
            || number("PRAGMA main.page_size")? != 4096
            || number("PRAGMA trusted_schema")? != 0
            || number("PRAGMA foreign_keys")? != 1
            || number("PRAGMA main.synchronous")? != 2
            || tx
                .query_row("PRAGMA main.journal_mode", [], |row| {
                    row.get::<_, String>(0)
                })
                .map_err(|_| UNAVAILABLE)?
                != "delete"
        {
            return Err(UNAVAILABLE);
        }
        // Stock migration 4 is deliberately a no-op, and upgraders keep
        // their existing version gates and backup logic in the Node owner.
        for version in ["meta", "v1", "v2", "v3", "v5", "v6"] {
            tx.execute_batch(&sql(&schema[version])?)
                .map_err(|_| UNAVAILABLE)?;
        }
        tx.execute(
            "INSERT INTO main.state_meta(key,value) VALUES
               ('extension_schema_version','6'),('schema_version','2')",
            [],
        )
        .map_err(|_| UNAVAILABLE)?;
        tx.execute_batch(&sql(&schema["readFences"])?)
            .map_err(|_| UNAVAILABLE)?;
        for entry in schema["handoff"].as_array().ok_or(UNAVAILABLE)? {
            let ddl = sql(&entry["sql"])?;
            tx.execute_batch(&ddl).map_err(|_| UNAVAILABLE)?;
            let name = entry["name"].as_str().ok_or(UNAVAILABLE)?;
            let kind = entry["type"].as_str().ok_or(UNAVAILABLE)?;
            let observed: (String, String) = tx
                .query_row(
                    "SELECT type,sql FROM main.sqlite_schema WHERE name=?1",
                    [name],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .map_err(|_| UNAVAILABLE)?;
            if observed.0 != kind || observed.1 != ddl {
                return Err(UNAVAILABLE);
            }
        }
        // Stock order: persist the epoch before installing guards. Do both
        // inside the same existing fresh migration transaction.
        tx.execute(
            "INSERT INTO main.state_meta(key,value) VALUES(?1,?2)",
            [&sealed.guards.epoch_key, &sealed.epoch],
        )
        .map_err(sql_error)?;
        for (_, ddl) in &sealed.guards.triggers {
            tx.execute_batch(ddl).map_err(sql_error)?;
        }
        sealed.verify_catalog(&tx)?;
        verify_stage(&tx)?;
        tx.commit().map_err(sql_error)?;
        verify_stage(db)?;
        exact_stage_names(self.state)?;
        Ok(sealed)
    }

    /// A new read-only connection must name the same originally sealed file
    /// under the original exclusion, with the exact complete inactive schema.
    pub(super) fn verify_fresh_stage_reopen(
        &self,
        db: &Connection,
        sealed: &SealedFreshStage,
    ) -> Result<()> {
        let check = |db: &Connection| -> Result<()> {
            self.verify()?;
            exact_stage_names(self.state)?;
            let actual = sqlite_main_identity(db).map_err(|_| UNAVAILABLE)?;
            let named =
                Slot::open(self.state, STAGE, self.directory_id.0).map_err(|_| UNAVAILABLE)?;
            if actual != sealed.id
                || named.identity != sealed.id
                || sealed.epoch.splitn(3, ':').nth(2) != Some(epoch_file_identity(&actual).as_str())
            {
                return Err(UNAVAILABLE);
            }
            Ok(())
        };
        if !matches!(self.mode, Mode::Exclusion)
            || !db.is_autocommit()
            || !db.is_readonly("main").map_err(sql_error)?
        {
            return Err(UNAVAILABLE);
        }
        // Hold one read snapshot for the entire catalog and epoch readback.
        // The connection itself is read-only and never takes a writer lease.
        let tx = db.unchecked_transaction().map_err(sql_error)?;
        check(&tx)?;
        sealed.verify_catalog(&tx)?;
        check(&tx)?;
        tx.commit().map_err(sql_error)?;
        check(db)
    }
}
