import { repositoryIntelligence } from '../repository/intelligence/service.js';
import { isTestPath } from '../repository/intelligence/languages.js';

async function relaiCodeInspect(workspace, config, args = {}, context = {}) {
  const options = { signal: context.signal, watch: context.watch };
  if (args.action === 'diagnostics' && !args.path) options.readinessContext = context;
  return repositoryIntelligence.codeInspect(workspace, config, args, options);
}

export { relaiCodeInspect, isTestPath };
