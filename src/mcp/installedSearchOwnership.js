import { relaiSearch } from '../bridge/search.js';

export const INSTALLED_SEARCH_OWNER = 'unselected';

// Other product roles still use the stock text Search. The selected Linux
// package replaces this entire module and excludes the legacy implementation.
export function selectSearchHandler({ inWorkspace, withWorkflowTaskContext, scheduleIntelligenceWarmup }) {
  return inWorkspace(async (workspace, config, args, context) => {
    const result = await relaiSearch(workspace, config, withWorkflowTaskContext(config, workspace, args, context), context);
    scheduleIntelligenceWarmup(workspace, config);
    return result;
  });
}
