const OWNED = 1;
const IMPACTED = 2;
const PACKAGE = 4;

// Map host workflow labels to facts, not weights. These labels are not
// filesystem admission and are never used here to open or authorize a path.
export function workflowPathEvidence(context) {
  const normalizeLabel = value => String(value || '').trim().replaceAll('\\', '/').replace(/^\.\//, '').replace(/\/$/, '');
  const owned = new Set((context.taskOwnedPaths || []).map(normalizeLabel));
  const impacted = new Set((context.impactedPaths || []).map(normalizeLabel));
  const packages = (context.packagePaths || []).map(normalizeLabel).filter(Boolean);
  return path => {
    const label = normalizeLabel(path);
    if (!label) return [0, 0];
    const mask = (owned.has(label) ? OWNED : 0)
      | (impacted.has(label) ? IMPACTED : 0)
      | (packages.some(p => label === p || label.startsWith(p + '/')) ? PACKAGE : 0);
    return [mask, Number(context.graphPathScores?.[label] || 0)];
  };
}
