// Unselected application roles only. Both installed Linux packages replace
// this complete registration, including the public worker projection.
import { repositoryIntelligence } from './service.js';

export function inspectRelated(workspace,config,args,context) {
  return repositoryIntelligence.codeInspect(workspace,config,args,{signal:context.signal, watch:context.watch});
}

export function projectRelated(base,query,zoekt,fallback,retrievalStatus,rank) {
  return {...base,query,retrieval:retrievalStatus(zoekt,fallback),...rank([...zoekt.results,...fallback.results])};
}
