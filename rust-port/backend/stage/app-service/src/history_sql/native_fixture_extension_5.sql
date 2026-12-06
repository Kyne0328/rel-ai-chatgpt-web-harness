
CREATE TABLE IF NOT EXISTS state_meta(
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS task_history(
  id TEXT PRIMARY KEY,
  updated_at_ms INTEGER NOT NULL,
  payload TEXT NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS task_history_updated_idx
  ON task_history(updated_at_ms DESC);
CREATE TABLE IF NOT EXISTS session_policies(
  workspace TEXT NOT NULL,
  task_id TEXT NOT NULL,
  updated_at_ms INTEGER NOT NULL,
  payload TEXT NOT NULL,
  PRIMARY KEY(workspace, task_id)
) STRICT;
CREATE INDEX IF NOT EXISTS session_policies_workspace_idx
  ON session_policies(workspace, updated_at_ms DESC);
CREATE TABLE IF NOT EXISTS analytics_months(
  month TEXT PRIMARY KEY,
  updated_at_ms INTEGER NOT NULL,
  payload TEXT NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS task_integrity_tasks(
  task_id TEXT PRIMARY KEY,
  updated_at_ms INTEGER NOT NULL,
  payload TEXT NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS task_integrity_tasks_updated_idx
  ON task_integrity_tasks(updated_at_ms DESC);
CREATE TABLE IF NOT EXISTS workspace_integrity(
  workspace TEXT PRIMARY KEY,
  updated_at_ms INTEGER NOT NULL,
  payload TEXT NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS workspace_integrity_updated_idx
  ON workspace_integrity(updated_at_ms DESC);

CREATE TABLE IF NOT EXISTS analytics_counter_state(
  month TEXT PRIMARY KEY,
  source_updated_at_ms INTEGER NOT NULL,
  dirty INTEGER NOT NULL
) STRICT;
CREATE TABLE IF NOT EXISTS analytics_counter_rows(
  month TEXT NOT NULL,
  bucket TEXT NOT NULL,
  kind TEXT NOT NULL,
  dimension_key TEXT NOT NULL,
  payload TEXT NOT NULL,
  PRIMARY KEY(month,bucket,kind,dimension_key)
) STRICT;
CREATE INDEX IF NOT EXISTS analytics_counter_rows_month_idx
  ON analytics_counter_rows(month,bucket,kind);
CREATE TABLE IF NOT EXISTS task_history_events(
  task_id TEXT NOT NULL,
  event_key TEXT NOT NULL,
  event_index INTEGER NOT NULL,
  task_updated_at_ms INTEGER NOT NULL,
  event_timestamp TEXT NOT NULL,
  workspace TEXT NOT NULL,
  session_id TEXT NOT NULL,
  payload TEXT NOT NULL,
  PRIMARY KEY(task_id,event_key)
) STRICT;
CREATE INDEX IF NOT EXISTS task_history_events_recent_idx
  ON task_history_events(event_timestamp DESC,task_updated_at_ms DESC,task_id ASC,event_index DESC);
CREATE TRIGGER IF NOT EXISTS task_history_events_after_insert
AFTER INSERT ON task_history
BEGIN
  DELETE FROM task_history_events WHERE task_id=NEW.id;
  INSERT OR REPLACE INTO task_history_events(
    task_id,event_key,event_index,task_updated_at_ms,event_timestamp,workspace,session_id,payload
  )
  SELECT
    NEW.id,
    COALESCE(
      NULLIF(CAST(json_extract(event.value,'$.eventId') AS TEXT),''),
      NULLIF(CAST(json_extract(event.value,'$.operationId') AS TEXT),''),
      NULLIF(CAST(json_extract(event.value,'$.id') AS TEXT),''),
      'index'
    ) || ':index:' || CAST(event.key AS TEXT),
    CAST(event.key AS INTEGER),
    NEW.updated_at_ms,
    COALESCE(
      CAST(json_extract(event.value,'$.timestamp') AS TEXT),
      CAST(json_extract(event.value,'$.ts') AS TEXT),
      CAST(json_extract(event.value,'$.at') AS TEXT),
      CAST(json_extract(event.value,'$.createdAt') AS TEXT),
      CAST(json_extract(event.value,'$.startedAt') AS TEXT),
      ''
    ),
    COALESCE(
      CAST(json_extract(event.value,'$.workspace') AS TEXT),
      CASE WHEN json_valid(NEW.payload) THEN CAST(json_extract(NEW.payload,'$.workspace') AS TEXT) END,
      ''
    ),
    COALESCE(
      CAST(json_extract(event.value,'$.sessionId') AS TEXT),
      CASE WHEN json_valid(NEW.payload) THEN CAST(json_extract(NEW.payload,'$.sessionId') AS TEXT) END,
      NEW.id
    ),
    event.value
  FROM json_each(
    CASE WHEN json_valid(NEW.payload) THEN NEW.payload ELSE '{"events":[]}' END,
    '$.events'
  ) AS event
  WHERE event.type='object';
END;
CREATE TRIGGER IF NOT EXISTS task_history_events_after_update
AFTER UPDATE OF updated_at_ms,payload ON task_history
BEGIN
  DELETE FROM task_history_events WHERE task_id=NEW.id;
  INSERT OR REPLACE INTO task_history_events(
    task_id,event_key,event_index,task_updated_at_ms,event_timestamp,workspace,session_id,payload
  )
  SELECT
    NEW.id,
    COALESCE(
      NULLIF(CAST(json_extract(event.value,'$.eventId') AS TEXT),''),
      NULLIF(CAST(json_extract(event.value,'$.operationId') AS TEXT),''),
      NULLIF(CAST(json_extract(event.value,'$.id') AS TEXT),''),
      'index'
    ) || ':index:' || CAST(event.key AS TEXT),
    CAST(event.key AS INTEGER),
    NEW.updated_at_ms,
    COALESCE(
      CAST(json_extract(event.value,'$.timestamp') AS TEXT),
      CAST(json_extract(event.value,'$.ts') AS TEXT),
      CAST(json_extract(event.value,'$.at') AS TEXT),
      CAST(json_extract(event.value,'$.createdAt') AS TEXT),
      CAST(json_extract(event.value,'$.startedAt') AS TEXT),
      ''
    ),
    COALESCE(
      CAST(json_extract(event.value,'$.workspace') AS TEXT),
      CASE WHEN json_valid(NEW.payload) THEN CAST(json_extract(NEW.payload,'$.workspace') AS TEXT) END,
      ''
    ),
    COALESCE(
      CAST(json_extract(event.value,'$.sessionId') AS TEXT),
      CASE WHEN json_valid(NEW.payload) THEN CAST(json_extract(NEW.payload,'$.sessionId') AS TEXT) END,
      NEW.id
    ),
    event.value
  FROM json_each(
    CASE WHEN json_valid(NEW.payload) THEN NEW.payload ELSE '{"events":[]}' END,
    '$.events'
  ) AS event
  WHERE event.type='object';
END;
CREATE TRIGGER IF NOT EXISTS task_history_events_after_delete
AFTER DELETE ON task_history
BEGIN
  DELETE FROM task_history_events WHERE task_id=OLD.id;
END;
INSERT OR REPLACE INTO task_history_events(
  task_id,event_key,event_index,task_updated_at_ms,event_timestamp,workspace,session_id,payload
)
SELECT
  task.id,
  COALESCE(
    NULLIF(CAST(json_extract(event.value,'$.eventId') AS TEXT),''),
    NULLIF(CAST(json_extract(event.value,'$.operationId') AS TEXT),''),
    NULLIF(CAST(json_extract(event.value,'$.id') AS TEXT),''),
    'index'
  ) || ':index:' || CAST(event.key AS TEXT),
  CAST(event.key AS INTEGER),
  task.updated_at_ms,
  COALESCE(
    CAST(json_extract(event.value,'$.timestamp') AS TEXT),
    CAST(json_extract(event.value,'$.ts') AS TEXT),
    CAST(json_extract(event.value,'$.at') AS TEXT),
    CAST(json_extract(event.value,'$.createdAt') AS TEXT),
    CAST(json_extract(event.value,'$.startedAt') AS TEXT),
    ''
  ),
  COALESCE(
    CAST(json_extract(event.value,'$.workspace') AS TEXT),
    CASE WHEN json_valid(task.payload) THEN CAST(json_extract(task.payload,'$.workspace') AS TEXT) END,
    ''
  ),
  COALESCE(
    CAST(json_extract(event.value,'$.sessionId') AS TEXT),
    CASE WHEN json_valid(task.payload) THEN CAST(json_extract(task.payload,'$.sessionId') AS TEXT) END,
    task.id
  ),
  event.value
FROM task_history AS task
CROSS JOIN json_each(
  CASE WHEN json_valid(task.payload) THEN task.payload ELSE '{"events":[]}' END,
  '$.events'
) AS event
WHERE event.type='object';
INSERT INTO state_meta(key,value) VALUES('task_history_event_index_v1','1')
  ON CONFLICT(key) DO UPDATE SET value=excluded.value;

DROP TRIGGER IF EXISTS task_history_events_after_insert;
DROP TRIGGER IF EXISTS task_history_events_after_update;
DROP TRIGGER IF EXISTS task_history_events_after_delete;
CREATE INDEX IF NOT EXISTS task_history_events_task_recent_idx
  ON task_history_events(task_id,event_timestamp DESC,task_updated_at_ms DESC,event_index DESC);
DELETE FROM task_history_events;
INSERT INTO task_history_events(
  task_id,event_key,event_index,task_updated_at_ms,event_timestamp,workspace,session_id,payload
)
SELECT
  task.id,
  CASE
    WHEN COALESCE(
      NULLIF(CAST(json_extract(event.value,'$.eventId') AS TEXT),''),
      NULLIF(CAST(json_extract(event.value,'$.operationId') AS TEXT),''),
      NULLIF(CAST(json_extract(event.value,'$.id') AS TEXT),'')
    ) IS NOT NULL
      THEN 'id:' || COALESCE(
        NULLIF(CAST(json_extract(event.value,'$.eventId') AS TEXT),''),
        NULLIF(CAST(json_extract(event.value,'$.operationId') AS TEXT),''),
        NULLIF(CAST(json_extract(event.value,'$.id') AS TEXT),'')
      )
    ELSE 'snapshot-index:' || CAST(event.key AS TEXT)
  END,
  CAST(event.key AS INTEGER),
  task.updated_at_ms,
  COALESCE(
    CAST(json_extract(event.value,'$.timestamp') AS TEXT),
    CAST(json_extract(event.value,'$.ts') AS TEXT),
    CAST(json_extract(event.value,'$.at') AS TEXT),
    CAST(json_extract(event.value,'$.createdAt') AS TEXT),
    CAST(json_extract(event.value,'$.startedAt') AS TEXT),
    ''
  ),
  COALESCE(
    CAST(json_extract(event.value,'$.workspace') AS TEXT),
    CASE WHEN json_valid(task.payload) THEN CAST(json_extract(task.payload,'$.workspace') AS TEXT) END,
    ''
  ),
  COALESCE(
    CAST(json_extract(event.value,'$.sessionId') AS TEXT),
    CASE WHEN json_valid(task.payload) THEN CAST(json_extract(task.payload,'$.sessionId') AS TEXT) END,
    task.id
  ),
  event.value
FROM task_history AS task
CROSS JOIN json_each(
  CASE WHEN json_valid(task.payload) THEN task.payload ELSE '{"events":[]}' END,
  '$.events'
) AS event
WHERE event.type='object'
ON CONFLICT(task_id,event_key) DO UPDATE SET
  event_index=excluded.event_index,
  task_updated_at_ms=excluded.task_updated_at_ms,
  event_timestamp=excluded.event_timestamp,
  workspace=excluded.workspace,
  session_id=excluded.session_id,
  payload=excluded.payload;
CREATE TRIGGER task_history_events_after_insert
AFTER INSERT ON task_history
BEGIN
  DELETE FROM task_history_events WHERE task_id=NEW.id AND event_key LIKE 'snapshot-index:%';
  INSERT INTO task_history_events(
    task_id,event_key,event_index,task_updated_at_ms,event_timestamp,workspace,session_id,payload
  )
  SELECT
    NEW.id,
    CASE
      WHEN COALESCE(
        NULLIF(CAST(json_extract(event.value,'$.eventId') AS TEXT),''),
        NULLIF(CAST(json_extract(event.value,'$.operationId') AS TEXT),''),
        NULLIF(CAST(json_extract(event.value,'$.id') AS TEXT),'')
      ) IS NOT NULL
        THEN 'id:' || COALESCE(
          NULLIF(CAST(json_extract(event.value,'$.eventId') AS TEXT),''),
          NULLIF(CAST(json_extract(event.value,'$.operationId') AS TEXT),''),
          NULLIF(CAST(json_extract(event.value,'$.id') AS TEXT),'')
        )
      ELSE 'snapshot-index:' || CAST(event.key AS TEXT)
    END,
    CAST(event.key AS INTEGER),
    NEW.updated_at_ms,
    COALESCE(
      CAST(json_extract(event.value,'$.timestamp') AS TEXT),
      CAST(json_extract(event.value,'$.ts') AS TEXT),
      CAST(json_extract(event.value,'$.at') AS TEXT),
      CAST(json_extract(event.value,'$.createdAt') AS TEXT),
      CAST(json_extract(event.value,'$.startedAt') AS TEXT),
      ''
    ),
    COALESCE(
      CAST(json_extract(event.value,'$.workspace') AS TEXT),
      CASE WHEN json_valid(NEW.payload) THEN CAST(json_extract(NEW.payload,'$.workspace') AS TEXT) END,
      ''
    ),
    COALESCE(
      CAST(json_extract(event.value,'$.sessionId') AS TEXT),
      CASE WHEN json_valid(NEW.payload) THEN CAST(json_extract(NEW.payload,'$.sessionId') AS TEXT) END,
      NEW.id
    ),
    event.value
  FROM json_each(
    CASE WHEN json_valid(NEW.payload) THEN NEW.payload ELSE '{"events":[]}' END,
    '$.events'
  ) AS event
  WHERE event.type='object'
  ON CONFLICT(task_id,event_key) DO UPDATE SET
    event_index=excluded.event_index,
    task_updated_at_ms=excluded.task_updated_at_ms,
    event_timestamp=excluded.event_timestamp,
    workspace=excluded.workspace,
    session_id=excluded.session_id,
    payload=excluded.payload;
END;
CREATE TRIGGER task_history_events_after_update
AFTER UPDATE OF updated_at_ms,payload ON task_history
BEGIN
  DELETE FROM task_history_events WHERE task_id=NEW.id AND event_key LIKE 'snapshot-index:%';
  INSERT INTO task_history_events(
    task_id,event_key,event_index,task_updated_at_ms,event_timestamp,workspace,session_id,payload
  )
  SELECT
    NEW.id,
    CASE
      WHEN COALESCE(
        NULLIF(CAST(json_extract(event.value,'$.eventId') AS TEXT),''),
        NULLIF(CAST(json_extract(event.value,'$.operationId') AS TEXT),''),
        NULLIF(CAST(json_extract(event.value,'$.id') AS TEXT),'')
      ) IS NOT NULL
        THEN 'id:' || COALESCE(
          NULLIF(CAST(json_extract(event.value,'$.eventId') AS TEXT),''),
          NULLIF(CAST(json_extract(event.value,'$.operationId') AS TEXT),''),
          NULLIF(CAST(json_extract(event.value,'$.id') AS TEXT),'')
        )
      ELSE 'snapshot-index:' || CAST(event.key AS TEXT)
    END,
    CAST(event.key AS INTEGER),
    NEW.updated_at_ms,
    COALESCE(
      CAST(json_extract(event.value,'$.timestamp') AS TEXT),
      CAST(json_extract(event.value,'$.ts') AS TEXT),
      CAST(json_extract(event.value,'$.at') AS TEXT),
      CAST(json_extract(event.value,'$.createdAt') AS TEXT),
      CAST(json_extract(event.value,'$.startedAt') AS TEXT),
      ''
    ),
    COALESCE(
      CAST(json_extract(event.value,'$.workspace') AS TEXT),
      CASE WHEN json_valid(NEW.payload) THEN CAST(json_extract(NEW.payload,'$.workspace') AS TEXT) END,
      ''
    ),
    COALESCE(
      CAST(json_extract(event.value,'$.sessionId') AS TEXT),
      CASE WHEN json_valid(NEW.payload) THEN CAST(json_extract(NEW.payload,'$.sessionId') AS TEXT) END,
      NEW.id
    ),
    event.value
  FROM json_each(
    CASE WHEN json_valid(NEW.payload) THEN NEW.payload ELSE '{"events":[]}' END,
    '$.events'
  ) AS event
  WHERE event.type='object'
  ON CONFLICT(task_id,event_key) DO UPDATE SET
    event_index=excluded.event_index,
    task_updated_at_ms=excluded.task_updated_at_ms,
    event_timestamp=excluded.event_timestamp,
    workspace=excluded.workspace,
    session_id=excluded.session_id,
    payload=excluded.payload;
END;
CREATE TRIGGER task_history_events_after_delete
AFTER DELETE ON task_history
BEGIN
  DELETE FROM task_history_events WHERE task_id=OLD.id;
END;
