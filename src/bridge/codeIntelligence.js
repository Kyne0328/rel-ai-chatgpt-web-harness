import { repositoryIntelligence } from '../repository/intelligence/service.js';
import { inspectTrace } from '../repository/intelligence/publicTrace.js';
import { inspectImpact } from '../repository/intelligence/publicImpact.js';
import { inspectRelated } from '../repository/intelligence/publicRelated.js';
import { inspectAudit } from '../repository/intelligence/publicAudit.js';
import { inspectArchitecture } from '../repository/intelligence/publicArchitecture.js';
import { inspectSymbol } from '../repository/intelligence/publicSymbol.js';
import { isTestPath } from '../repository/intelligence/languages.js';

async function relaiCodeInspect(workspace, config, args = {}, context = {}) {
  const options = { signal: context.signal, watch: context.watch };
  if (String(args.action || '').trim().toLowerCase() === 'trace') {
    return inspectTrace(workspace,config,{...args,action:'trace'},context,(query,signal) =>
      repositoryIntelligence.traceFacts(workspace,config,query,{...options,signal}));
  }
  if (String(args.action || '').trim().toLowerCase() === 'related') {
    return inspectRelated(workspace,config,{...args,action:'related'},context,(query,signal) =>
      repositoryIntelligence.relatedFacts(workspace,config,query,{...options,signal}));
  }
  if (String(args.action || '').trim().toLowerCase() === 'audit') {
    return inspectAudit(workspace,config,{...args,action:'audit'},context,(query,signal) =>
      repositoryIntelligence.auditFacts(workspace,config,query,{...options,signal}));
  }
  if (String(args.action || '').trim().toLowerCase() === 'architecture') {
    return inspectArchitecture(workspace,config,{...args,action:'architecture'},context,(query,signal) =>
      repositoryIntelligence.architectureFacts(workspace,config,query,{...options,signal}));
  }
  if (String(args.action || '').trim().toLowerCase() === 'symbol') {
    return inspectSymbol(workspace,config,{...args,action:'symbol'},context,(query,signal) =>
      repositoryIntelligence.symbolFacts(workspace,config,query,{...options,signal}));
  }
  if (String(args.action || '').trim().toLowerCase() === 'impact') {
    return inspectImpact(workspace,config,{...args,action:'impact'},context,(query,signal) =>
      repositoryIntelligence.impactFacts(workspace,config,query,{...options,signal}));
  }
  if (args.action === 'diagnostics' && !args.path) options.readinessContext = context;
  if (['hover','references','definition','implementation'].includes(String(args.action || '').toLowerCase())) options.locationContext = context;
  return repositoryIntelligence.codeInspect(workspace, config, args, options);
}

export { relaiCodeInspect, isTestPath };
