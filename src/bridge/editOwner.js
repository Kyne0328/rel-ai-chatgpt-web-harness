import { STAGED_WRITE_BYTE_THRESHOLD, STAGED_WRITE_LINE_THRESHOLD } from './writeGuidance.js';

const EDIT_FORM_GUIDANCE = 'Use exactly one public edit form: { semantic:{ action:"rename", path, line, column, newName } } for language-server rename, { symbolEdit:{ action, symbol, content, path? } } for an indexed structural symbol edit, { path, content } for a complete text file, { path, file } for a native ChatGPT file, { path, oldText, newText } or { path, replacements } for exact replacement, { updateText } for a patch, { edits } for an atomic batch, or { envAction, ... } for secret-safe environment work.';

function assertSupportedEditForm(args = {}) {
  const has = field => Object.hasOwn(args, field);
  const hasEnv = typeof args.envAction === 'string' && args.envAction.trim().length > 0;
  const hasStage = typeof args.stage === 'string' && args.stage.trim().length > 0;
  const hasSemantic = has('semantic');
  const hasSymbol = has('symbolEdit');
  const hasBatch = has('edits');
  const hasPatch = has('updateText');
  const hasContent = has('content');
  const hasFile = has('file');
  const hasExact = ['oldText', 'newText', 'replacements', 'occurrence'].some(has);

  if (hasEnv) {
    if (hasStage || hasSemantic || hasSymbol || hasBatch || hasPatch || hasContent || hasFile || hasExact || has('writeId')) {
      throw new Error(`relai_edit envAction cannot be combined with another edit form. ${EDIT_FORM_GUIDANCE}`);
    }
    return;
  }

  if (hasStage) {
    if (hasSemantic || hasSymbol || hasBatch || hasFile || hasExact || has('envAction')) {
      throw new Error(`relai_edit staged operations cannot be combined with exact, batch, or environment fields. ${EDIT_FORM_GUIDANCE}`);
    }
    const stage = String(args.stage).trim().toLowerCase();
    const chunkCount = Number(hasPatch) + Number(hasContent);
    if ((stage === 'start' || stage === 'append') && chunkCount !== 1) {
      throw new Error(`relai_edit stage='${stage}' requires exactly one of content or updateText.`);
    }
    if ((stage === 'commit' || stage === 'abort') && chunkCount !== 0) {
      throw new Error(`relai_edit stage='${stage}' does not accept content or updateText; pass only writeId or path to identify the staged edit.`);
    }
    if (stage === 'start' && hasContent && !String(args.path || '').trim()) {
      throw new Error("relai_edit stage='start' requires path when staging complete-file content.");
    }
    return;
  }

  if (has('envAction')) {
    throw new Error(`relai_edit envAction must be a non-empty supported action. ${EDIT_FORM_GUIDANCE}`);
  }
  if (hasSemantic) {
    if (hasSymbol || hasBatch || hasPatch || hasContent || hasFile || hasExact || has('writeId')) {
      throw new Error(`relai_edit semantic rename cannot be combined with another edit form. ${EDIT_FORM_GUIDANCE}`);
    }
    if (!args.semantic || typeof args.semantic !== 'object' || Array.isArray(args.semantic) || args.semantic.action !== 'rename') {
      throw new Error('relai_edit semantic currently supports only { action:"rename", path, line, column, newName }.');
    }
    return;
  }
  if (hasSymbol) {
    if (hasBatch || hasPatch || hasContent || hasFile || hasExact || has('writeId')) {
      throw new Error(`relai_edit symbolEdit cannot be combined with another edit form. ${EDIT_FORM_GUIDANCE}`);
    }
    if (!args.symbolEdit || typeof args.symbolEdit !== 'object' || Array.isArray(args.symbolEdit)) {
      throw new Error('relai_edit symbolEdit must be an object.');
    }
    return;
  }
  if (has('writeId')) {
    throw new Error(`relai_edit writeId is valid only with stage. ${EDIT_FORM_GUIDANCE}`);
  }

  const selected = [hasBatch, hasPatch, hasContent, hasFile, hasExact].filter(Boolean).length;
  if (selected > 1) {
    throw new Error(`relai_edit received ambiguous, conflicting primary edit forms. ${EDIT_FORM_GUIDANCE}`);
  }
  if (selected === 0) {
    throw new Error(`relai_edit received no primary edit forms and must provide one of them. ${EDIT_FORM_GUIDANCE}`);
  }
  if (hasBatch || hasPatch) return;
  if (!String(args.path || '').trim()) {
    throw new Error(`relai_edit path is required for complete content and exact replacement forms. ${EDIT_FORM_GUIDANCE}`);
  }
  if (hasContent || hasFile) return;

  const hasOldText = has('oldText');
  const hasNewText = has('newText');
  const hasReplacements = has('replacements');
  if (hasReplacements && (hasOldText || hasNewText || has('occurrence'))) {
    throw new Error('relai_edit exact replacement accepts oldText+newText+occurrence OR replacements:[...], not both.');
  }
  if (!hasReplacements && (!hasOldText || !hasNewText)) {
    throw new Error('relai_edit exact replacement requires both oldText and newText.');
  }
  if (hasOldText && (typeof args.oldText !== 'string' || args.oldText.length === 0)) {
    throw new Error('relai_edit oldText must be a non-empty string. Use content for a complete file replacement.');
  }
}

// Source and other unselected roles. The Linux production registrations
// replace this module entirely; there is no selected-to-stock fallback.
export async function executeEdit(_project,_config,args,_context,host) {
  assertSupportedEditForm(args);
  const {stage,dryRun,runChecks,returnDiff} = host.facts;
  if (stage === 'invalid') throw new Error('relai_edit stage must be one of: start, append, commit, abort.');
  if (stage && stage !== 'commit' && dryRun) throw new Error('Staged payload start, append, and abort do not support dryRun. No payload was changed.');
  const form = args.file ? 'artifact' : args.semantic ? 'semantic' : host.facts.env ? 'environment'
    : stage ? 'stage' : Array.isArray(args.edits) && args.edits.length ? 'batch' : args.symbolEdit ? 'symbol'
      : args.updateText ? 'patch' : typeof args.content === 'string' ? 'content' : 'exact';
  const {rows,payloadPatch} = await host.prepare(form,stage);
  const patch = payloadPatch ?? (stage === 'start' && typeof args.updateText === 'string');
  if (stage === 'append' && patch !== (typeof args.updateText === 'string')) {
    throw new Error(patch ? 'Staged payload is a patch, not a full-file write. Append updateText instead.'
      : 'Staged payload is a full-file write, not a patch. Append content instead.');
  }
  const recipes = rows.map(row => (row.old || row.replacements) ? 'replace'
    : row.bytes > STAGED_WRITE_BYTE_THRESHOLD || row.lines > STAGED_WRITE_LINE_THRESHOLD ? 'write:staged' : 'write');
  const result = await host.perform({form,stage,patch,recipes,dryRun});
  const post = !stage || stage === 'commit';
  return host.complete({form,ok:result.ok,mutationEffect:result.mutationEffect || (dryRun || !result.changed ? 'none' : 'applied'),
    post,runChecks:post && !dryRun && runChecks,returnDiff:post && !dryRun && returnDiff && form !== 'environment'});
}
