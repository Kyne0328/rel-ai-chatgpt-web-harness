// Replaced in both selected Linux payloads. This standalone implementation
// remains available to the unselected developer and desktop runtimes.
export async function inspectHover(workspace,config,args,_context,
  {nativeInspect,options,observe,resolveAnchor,attachFallback,evidence}) {
  const native = args.symbol ? await nativeInspect(workspace,config,{...args,action:'symbol'},options) : null;
  const anchor = resolveAnchor(args,native);
  if (!anchor) return attachFallback(native,null,'No concrete symbol location was available for language-server resolution.','hover');
  const lsp = await observe(anchor,options.signal);
  if (!lsp.available) return attachFallback(native,lsp,lsp.error || lsp.reason,'hover');
  return {ok:true,workspace:workspace.alias,action:'hover',symbol:args.symbol || native?.symbol,
    hover:lsp.result,definitions:native?.definitions || [],
    intelligence:evidence(lsp.provider,native ? ['relai-native'] : [],false,lsp.status)};
}
