// Canonical ordered SQL shared with the native fresh-Work initializer.
// This is declaration only. Startup, migrations and adoption stay with their owner.
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';

type SchemaLines = readonly string[];
type Entry = Readonly<{ type: 'table' | 'trigger'; name: string; sql: SchemaLines }>;
const bytes = readFileSync(new URL('../crates/relai-work/schema/workStateMigrationSchema.json', import.meta.url));
if (createHash('sha256').update(bytes).digest('hex')
  !== '5451b48f87f9c8af7d88f2dbb0eaf36c6c6443af7a2a7329fde05079715b0168') {
  throw new Error('The bundled Work state migration schema changed.');
}
const source = JSON.parse(bytes.toString('utf8')) as Readonly<{
  meta: SchemaLines; v1: SchemaLines; v2: SchemaLines; v3: SchemaLines;
  v5: SchemaLines; v6: SchemaLines; readFences: SchemaLines; handoff: readonly Entry[];
}>;
const sql = (lines: SchemaLines): string => lines.join('\n');

export const META_SCHEMA_SQL = sql(source.meta);
export const SCHEMA_V1_SQL = sql(source.v1);
export const SCHEMA_V2_SQL = sql(source.v2);
export const SCHEMA_V3_SQL = sql(source.v3);
export const SCHEMA_V5_SQL = sql(source.v5);
export const TASK_HISTORY_PROJECTION_SCHEMA_SQL = sql(source.v6);
export const TASK_HISTORY_READ_FENCES_SQL = sql(source.readFences);
export const WORK_READ_HANDOFF_SCHEMA = Object.freeze(
  source.handoff.map(entry => Object.freeze({ ...entry, sql: sql(entry.sql) }))
);
