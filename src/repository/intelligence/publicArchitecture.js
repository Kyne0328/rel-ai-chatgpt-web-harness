// Stock-only public owner. The selected archives replace this entire module;
// private context planning and Audit keep their existing graph consumers.
import { repositoryIntelligence } from './service.js';
import { analyzeArchitecture } from './architecture.js';

export function inspectArchitecture(workspace,config,args,context) {
  return repositoryIntelligence.codeInspect(workspace,config,args,{signal:context.signal,watch:context.watch});
}

export function projectArchitecture(base,db,options,crossWorkspace) {
  const result = analyzeArchitecture(db,options);
  return {...base,...result,architecture:{...result.architecture,crossWorkspace}};
}
