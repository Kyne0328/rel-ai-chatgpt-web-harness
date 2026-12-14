// Unselected roles only. Selected packages replace this complete module,
// including the old worker projection, with the installed Rust registration.
export function projectReferences(base,symbol,definitions,references) {
  return { ...base, symbol, definitions, ...references };
}

export async function inspectReferences(workspace,config,args,context,
  {nativeInspect,options,resolveAnchor,attachFallback,evidence,observe}) {
  if (args.symbol) {
    const native = await nativeInspect(workspace, config, args, options);
    return { ...native, intelligence: evidence('relai-native', [], false) };
  }
  const anchor = resolveAnchor(args,null);
  if (!anchor) return attachFallback(null,null,'No concrete symbol location was available for language-server resolution.','references');
  const lsp = await observe(anchor,options.signal);
  if (!lsp.available) return attachFallback(null,lsp,lsp.error || lsp.reason,'references');
  const items = dedupeLocations(lsp.result || []);
  return {
    ok: true, workspace: workspace.alias, action: 'references', items,
    matchCount: items.length, referenceCount: items.length, callCount: 0, truncated: false,
    intelligence: evidence(lsp.provider, [], false, lsp.status)
  };
}

function dedupeLocations(items) {
  const seen = new Set();
  const result = [];
  for (const item of items) {
    const key = `${item.path}:${item.line}:${item.column || 0}`;
    if (seen.has(key)) continue;
    seen.add(key);
    result.push(item);
  }
  return result;
}
