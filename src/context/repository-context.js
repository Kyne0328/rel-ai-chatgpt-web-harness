function compactProjectInstructions(value) {
  if (!value || typeof value !== 'object') return undefined;
  const sources = strings(value.sources);
  const content = String(value.content || '');
  const rejectedSources = Array.isArray(value.rejectedSources) ? value.rejectedSources : [];
  const error = String(value.error || '').trim();
  if (!sources.length && !content && !rejectedSources.length && !error) return undefined;
  return prune({
    sources,
    content,
    ...(value.engineeringWorkflow ? { engineeringWorkflow: String(value.engineeringWorkflow) } : {}),
    truncated: value.truncated === true ? true : undefined,
    ...(sources.length > 1 && value.precedence ? { precedence: String(value.precedence) } : {}),
    ...(String(value.targetPath || '.') !== '.' ? { targetPath: String(value.targetPath) } : {}),
    ...(rejectedSources.length ? { rejectedSources } : {}),
    ...(error ? { error } : {})
  });
}

function strings(value) {
  return Array.isArray(value) ? value.map(item => String(item || '').trim()).filter(Boolean) : [];
}

function prune(value) {
  return Object.fromEntries(Object.entries(value).filter(([, child]) => child !== undefined));
}

export { compactProjectInstructions, strings as repositoryStrings, prune as pruneRepository };
