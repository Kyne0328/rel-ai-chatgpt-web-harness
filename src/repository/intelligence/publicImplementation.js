// Only unselected application roles keep this action. Linux packages replace
// it with the installed Rust registration; the language server stays shared.
export async function inspectImplementation(workspace,config,args,_context,
  {nativeInspect,options,observe,resolveAnchor,attachFallback,evidence}) {
  const native = args.symbol ? await nativeInspect(workspace,config,{...args,action:'symbol'},options) : null;
  const anchor = resolveAnchor(args,native);
  if (!anchor) return attachFallback(native,null,'No concrete symbol location was available for language-server resolution.','implementation');
  const lsp = await observe(anchor,options.signal);
  if (!lsp.available) return attachFallback(native,lsp,lsp.error || lsp.reason,'implementation');
  return {ok:true,workspace:workspace.alias,action:'implementation',symbol:args.symbol || native?.symbol,
    implementations:lsp.result,implementationCount:lsp.result.length,
    intelligence:evidence(lsp.provider,native ? ['relai-native'] : [],false,lsp.status)};
}
