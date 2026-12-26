// Source/unselected public discovery projection. Selected packaging replaces
// this entire module with its sealed Rust catalog reader.
import { compactPublicInputSchema } from './publicSchema.js';

const LOCAL_DEVELOPER_SECURITY_SCHEMES = Object.freeze([Object.freeze({ type: 'noauth' })]);
const PUBLIC_DISCOVERY_OUTPUT_FIELDS = Object.freeze(['ok']);
const TOOL_INVOCATION_STATUS = Object.freeze({
  relai_compose: ['Composing Rel.AI tools…', 'Composition finished'],
  relai_work: ['Updating Rel.AI task…', 'Rel.AI task updated'],
  relai_snapshot: ['Scanning repository…', 'Repository scanned'],
  relai_read: ['Reading repository…', 'Repository read'],
  relai_search: ['Searching repository…', 'Repository searched'],
  relai_inspect: ['Inspecting code…', 'Code inspected'],
  relai_edit: ['Applying changes…', 'Changes applied'],
  relai_exec: ['Running command…', 'Command finished'],
  relai_process: ['Managing process…', 'Process updated'],
  relai_serial: ['Using serial console…', 'Serial console updated'],
  relai_ssh: ['Using SSH console…', 'SSH console updated'],
  relai_ui: ['Testing local UI…', 'Local UI tested'],
  relai_browser: ['Using local browser…', 'Local browser updated'],
  relai_desktop: ['Using local desktop…', 'Desktop action finished'],
  relai_computer: ['Controlling computer… Press Esc to stop.', 'Computer action finished'],
  relai_validate: ['Validating changes…', 'Validation finished'],
  relai_changes: ['Reviewing changes…', 'Changes reviewed'],
  relai_publish: ['Publishing changes…', 'Changes published']
});
export function loadPublicToolCatalog(schemas, catalogByName) {
  return Object.freeze(schemas.map(schema =>
    Object.freeze(buildPublicToolSchema(schema, catalogByName.get(schema.name)))));
}

function buildPublicToolSchema(schema, catalogTool) {
  const invocationMetadata = toolInvocationMetadata(schema.name);
  const meta = Object.freeze({
    securitySchemes: LOCAL_DEVELOPER_SECURITY_SCHEMES,
    ...(invocationMetadata || {}),
    ...(schema.name === 'relai_edit' ? { 'openai/fileParams': ['file'] } : {})
  });
  return {
    ...schema,
    _meta: meta,
    inputSchema: compactPublicInputSchema(schema.name, schema.inputSchema, catalogTool),
    outputSchema: compactPublicOutputSchema(schema.outputSchema)
  };
}

function toolInvocationMetadata(name) {
  const status = TOOL_INVOCATION_STATUS[name];
  if (!status) return undefined;
  return Object.freeze({
    'openai/toolInvocation/invoking': status[0],
    'openai/toolInvocation/invoked': status[1]
  });
}

function compactPublicOutputSchema(schema) {
  const properties = {};
  for (const name of PUBLIC_DISCOVERY_OUTPUT_FIELDS) {
    const field = schema?.properties?.[name];
    if (field) properties[name] = field;
  }
  return {
    type: 'object',
    properties,
    required: ['ok'],
    additionalProperties: true
  };
}
