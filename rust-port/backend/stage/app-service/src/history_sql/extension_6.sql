-- Rel.AI MCP 1.3.0, Copyright 2026 Kyne. Apache-2.0.
-- Evaluated from src/taskHistoryProjectionSchema.ts at d3fe775b8f61d858c6e205fba970bc4a21f43376.

CREATE TABLE IF NOT EXISTS task_history_summaries(
  id TEXT PRIMARY KEY, updated_at_ms INTEGER NOT NULL,
  status TEXT NOT NULL, workspace TEXT NOT NULL, conversation_id TEXT NOT NULL,
  payload TEXT NOT NULL, bytes INTEGER NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS task_history_summaries_recent_idx
  ON task_history_summaries(updated_at_ms DESC,id ASC);
CREATE INDEX IF NOT EXISTS task_history_summaries_workspace_idx
  ON task_history_summaries(workspace,updated_at_ms DESC,id ASC);
CREATE INDEX IF NOT EXISTS task_history_summaries_conversation_idx
  ON task_history_summaries(workspace,conversation_id,updated_at_ms DESC,id ASC);
CREATE TABLE IF NOT EXISTS task_history_storage_usage(
  kind TEXT PRIMARY KEY, bytes INTEGER NOT NULL
) STRICT;
INSERT INTO task_history_summaries(id,updated_at_ms,status,workspace,conversation_id,payload,bytes)
  SELECT id, updated_at_ms,
    CASE WHEN json_valid(payload) THEN lower(COALESCE(json_extract(payload, '$.status'), '')) ELSE 'invalid' END,
    CASE WHEN json_valid(payload) THEN COALESCE(json_extract(payload, '$.workspace'), '') ELSE '' END,
    CASE WHEN json_valid(payload) THEN COALESCE(json_extract(payload, '$.correlation.conversationId'), '') ELSE '' END,
    CASE WHEN json_valid(payload) THEN json_set(
    json_remove(payload, '$.events', '$.workflowEvidence'), '$.events',
    CASE WHEN json_type(payload, '$.events') = 'array'
      AND json_array_length(json_extract(payload, '$.events')) = 1
      AND json_type(payload, '$.events[0]') = 'object'
      THEN json_array(json(json_extract(payload, '$.events[0]')))
      ELSE json('[]') END
  ) ELSE payload END, length(CAST(payload AS BLOB)) FROM task_history WHERE true
  ON CONFLICT(id) DO UPDATE SET updated_at_ms=excluded.updated_at_ms,
    status=excluded.status,workspace=excluded.workspace,conversation_id=excluded.conversation_id,payload=excluded.payload,bytes=excluded.bytes;
INSERT INTO task_history_storage_usage(kind,bytes)
  VALUES('history',(SELECT COALESCE(SUM(bytes),0) FROM task_history_summaries)),
    ('events',(SELECT COALESCE(SUM(length(CAST(payload AS BLOB))),0) FROM task_history_events))
  ON CONFLICT(kind) DO UPDATE SET bytes=excluded.bytes;

CREATE TRIGGER IF NOT EXISTS task_history_summaries_after_insert
AFTER INSERT ON task_history
BEGIN
  INSERT INTO task_history_summaries(id,updated_at_ms,status,workspace,conversation_id,payload,bytes)
    VALUES(NEW.id, NEW.updated_at_ms,
    CASE WHEN json_valid(NEW.payload) THEN lower(COALESCE(json_extract(NEW.payload, '$.status'), '')) ELSE 'invalid' END,
    CASE WHEN json_valid(NEW.payload) THEN COALESCE(json_extract(NEW.payload, '$.workspace'), '') ELSE '' END,
    CASE WHEN json_valid(NEW.payload) THEN COALESCE(json_extract(NEW.payload, '$.correlation.conversationId'), '') ELSE '' END,
    CASE WHEN json_valid(NEW.payload) THEN json_set(
    json_remove(NEW.payload, '$.events', '$.workflowEvidence'), '$.events',
    CASE WHEN json_type(NEW.payload, '$.events') = 'array'
      AND json_array_length(json_extract(NEW.payload, '$.events')) = 1
      AND json_type(NEW.payload, '$.events[0]') = 'object'
      THEN json_array(json(json_extract(NEW.payload, '$.events[0]')))
      ELSE json('[]') END
  ) ELSE NEW.payload END, length(CAST(NEW.payload AS BLOB)))
    ON CONFLICT(id) DO UPDATE SET updated_at_ms=excluded.updated_at_ms,
      status=excluded.status,workspace=excluded.workspace,conversation_id=excluded.conversation_id,payload=excluded.payload,bytes=excluded.bytes;
END;

CREATE TRIGGER IF NOT EXISTS task_history_summaries_after_update
AFTER UPDATE OF updated_at_ms,payload ON task_history
BEGIN
  INSERT INTO task_history_summaries(id,updated_at_ms,status,workspace,conversation_id,payload,bytes)
    VALUES(NEW.id, NEW.updated_at_ms,
    CASE WHEN json_valid(NEW.payload) THEN lower(COALESCE(json_extract(NEW.payload, '$.status'), '')) ELSE 'invalid' END,
    CASE WHEN json_valid(NEW.payload) THEN COALESCE(json_extract(NEW.payload, '$.workspace'), '') ELSE '' END,
    CASE WHEN json_valid(NEW.payload) THEN COALESCE(json_extract(NEW.payload, '$.correlation.conversationId'), '') ELSE '' END,
    CASE WHEN json_valid(NEW.payload) THEN json_set(
    json_remove(NEW.payload, '$.events', '$.workflowEvidence'), '$.events',
    CASE WHEN json_type(NEW.payload, '$.events') = 'array'
      AND json_array_length(json_extract(NEW.payload, '$.events')) = 1
      AND json_type(NEW.payload, '$.events[0]') = 'object'
      THEN json_array(json(json_extract(NEW.payload, '$.events[0]')))
      ELSE json('[]') END
  ) ELSE NEW.payload END, length(CAST(NEW.payload AS BLOB)))
    ON CONFLICT(id) DO UPDATE SET updated_at_ms=excluded.updated_at_ms,
      status=excluded.status,workspace=excluded.workspace,conversation_id=excluded.conversation_id,payload=excluded.payload,bytes=excluded.bytes;
END;
CREATE TRIGGER IF NOT EXISTS task_history_summaries_after_delete AFTER DELETE ON task_history
BEGIN DELETE FROM task_history_summaries WHERE id=OLD.id; END;

CREATE TRIGGER IF NOT EXISTS task_history_summaries_bytes_after_insert AFTER INSERT ON task_history_summaries
BEGIN UPDATE task_history_storage_usage SET bytes=bytes+NEW.bytes WHERE kind='history'; END;
CREATE TRIGGER IF NOT EXISTS task_history_summaries_bytes_after_update AFTER UPDATE ON task_history_summaries
WHEN NEW.bytes <> OLD.bytes
BEGIN UPDATE task_history_storage_usage SET bytes=bytes+NEW.bytes-OLD.bytes WHERE kind='history'; END;
CREATE TRIGGER IF NOT EXISTS task_history_summaries_bytes_after_delete AFTER DELETE ON task_history_summaries
BEGIN UPDATE task_history_storage_usage SET bytes=bytes-OLD.bytes WHERE kind='history'; END;

CREATE TRIGGER IF NOT EXISTS task_history_events_bytes_after_insert AFTER INSERT ON task_history_events
BEGIN UPDATE task_history_storage_usage SET bytes=bytes+length(CAST(NEW.payload AS BLOB)) WHERE kind='events'; END;
CREATE TRIGGER IF NOT EXISTS task_history_events_bytes_after_update AFTER UPDATE ON task_history_events
WHEN NEW.payload <> OLD.payload
BEGIN UPDATE task_history_storage_usage SET bytes=bytes+length(CAST(NEW.payload AS BLOB))-length(CAST(OLD.payload AS BLOB)) WHERE kind='events'; END;
CREATE TRIGGER IF NOT EXISTS task_history_events_bytes_after_delete AFTER DELETE ON task_history_events
BEGIN UPDATE task_history_storage_usage SET bytes=bytes-length(CAST(OLD.payload AS BLOB)) WHERE kind='events'; END;
