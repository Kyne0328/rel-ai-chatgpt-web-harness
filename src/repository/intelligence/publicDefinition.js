// Replaced in selected Linux packages. Only unselected application roles
// retain this JavaScript action; the provider session itself is shared.
export async function inspectDefinition(workspace,config,args,_context,
  {nativeInspect,options,observe,resolveAnchor,attachFallback,evidence}) {
  const native = args.symbol ? await nativeInspect(workspace,config,{...args,action:'symbol'},options) : null;
  const anchor = resolveAnchor(args,native);
  if (!anchor) return attachFallback(native,null,'No concrete symbol location was available for language-server resolution.','definition');
  const lsp = await observe(anchor,options.signal);
  if (!lsp.available) return attachFallback(native,lsp,lsp.error || lsp.reason,'definition');
  return {ok:true,workspace:workspace.alias,action:'definition',symbol:args.symbol || native?.symbol,
    definitions:lsp.result,definitionCount:lsp.result.length,nativeDefinitions:native?.definitions || [],
    intelligence:evidence(lsp.provider,native ? ['relai-native'] : [],false,lsp.status)};
}
