// The selected Linux npm and Debian roles replace this entire module. Both
// the standalone projection and the multi-source merge stay stock-only.
import { repositoryIntelligence } from './service.js';
import { analyzeArchitecture } from './architecture.js';
import { privateDiagnosticReadiness } from './privateReadiness.js';

const NEXT = 'Audit fast path: review modules/entryPoints/hotspots/cycles, then read recommended entry points and run relai_validate checks.';

export function inspectAudit(workspace,config,args,context) {
  return repositoryIntelligence.codeInspect(workspace,config,args,{signal:context.signal,watch:context.watch});
}

export function projectAudit(base,db,options,crossWorkspace,facts) {
  const graph = analyzeArchitecture(db,options);
  return {...base,...graph,architecture:{...graph.architecture,crossWorkspace,strategy:'audit-fast',
    stale:Boolean(base.index?.stale),backgroundRefresh:Boolean(base.index?.backgroundRefresh)},
    readiness:privateDiagnosticReadiness(facts),next:NEXT};
}

export function mergeAudit(merged,results) {
  const readiness = results.find(item => item.result.readiness)?.result.readiness;
  return {...merged,action:'audit',architecture:{...merged.architecture,strategy:'multi-source-audit-fast'},
    ...(readiness ? {readiness} : {}),next:NEXT};
}
