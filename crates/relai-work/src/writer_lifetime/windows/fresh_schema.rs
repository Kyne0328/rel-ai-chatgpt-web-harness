//! Fresh staging schema only, shared with the packaged service's migrations.
//! No publishing, enrollment, settlement readiness, or existing-state migration.
use super::*;
use serde_json::Value;
use sha2::{Digest, Sha256};

pub(super) const STAGE: &str = "unpublished-work-v2.sqlite";
const SCHEMA: &[u8] = include_bytes!("../../../schema/workStateMigrationSchema.json");
const SHA: &str = "5451b48f87f9c8af7d88f2dbb0eaf36c6c6443af7a2a7329fde05079715b0168";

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
    /// This method cannot open or publish a database, set a writer epoch or
    /// mark Work settlement ready. Do not reuse on an existing state profile.
    pub fn initialize_fresh_stage_schema(&self, db: &mut Connection) -> Result<()> {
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
        db.execute_batch(
            "PRAGMA trusted_schema=OFF; PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL",
        )
        .map_err(|_| UNAVAILABLE)?;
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
        verify_stage(&tx)?;
        tx.commit().map_err(|_| UNAVAILABLE)?;
        verify_stage(db)?;
        exact_stage_names(self.state)
    }
}
