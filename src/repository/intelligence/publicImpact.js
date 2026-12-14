// Only unselected roles execute these projections. Linux npm and Debian
// replace the complete module, including this worker-side formatter.
import { repositoryIntelligence } from './service.js';

export function inspectImpact(workspace,config,args,context) {
  return repositoryIntelligence.codeInspect(workspace,config,args,{signal:context.signal,watch:context.watch});
}

export function projectImpact(base,symbol,impact,learnedValidation) {
  const {definitions,references,referenceCount,affectedTests} = impact;
  return {...base,...(symbol ? {symbol} : {}),definitions,references,referenceCount,
    calls:references.filter(item => item.classification === 'call'),
    ...impact,
    next:affectedTests.length ? 'Run the listed tests or relai_validate checks after the final mutation.'
      : 'No directly connected test file was identified; use diagnostics to review available validation commands.',
    ...learnedValidation};
}
