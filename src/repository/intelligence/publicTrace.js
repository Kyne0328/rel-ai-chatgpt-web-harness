// Unselected packages only. The selected installation removes this entire
// projection and registers the canonical Rust Trace owner instead.
import { repositoryIntelligence } from './service.js';

export function inspectTrace(workspace,config,args,context) {
  return repositoryIntelligence.codeInspect(workspace,config,args,{signal:context.signal,watch:context.watch});
}

export function projectTrace(definitions, references, impact, relatedSymbols, maxResults) {
  const definitionPaths = new Set(definitions.map(item => item.path));
  const directCallers = references.items.filter(item => item.classification === 'call');
  const importers = references.items.filter(item => item.classification === 'import');
  const uiSurfaces = impact.impactedPaths.filter(item => /(?:^|\/)(?:ui|electron|public|renderer|components?|features?)(?:\/|$)/i.test(item.path)).slice(0, maxResults);
  const testSurfaces = impact.affectedTests.slice(0, maxResults);
  const registrationSurfaces = impact.impactedPaths.filter(item => /(?:registry|schema|handlers|tools|routes?|mcpServer|http)/i.test(item.path)).slice(0, maxResults);
  const recommendedReadOrder = [
    ...definitions.map(item => item.path), ...directCallers.map(item => item.path), ...registrationSurfaces.map(item => item.path), ...testSurfaces
  ].filter((value, index, values) => value && values.indexOf(value) === index).slice(0, maxResults);
  return {
    definitions, definitionPaths: [...definitionPaths], directCallers, importers,
    references: references.items.slice(0, maxResults), indirectImpact: impact.impactedPaths.slice(0, maxResults),
    importEdges: impact.importEdges, relatedSymbols, affectedTests: testSurfaces, uiSurfaces, registrationSurfaces, recommendedReadOrder,
    summary: { definitions: definitions.length, directCalls: directCallers.length, imports: importers.length, impactedPaths: impact.impactedPathCount, affectedTests: impact.affectedTests.length },
    truncated: impact.truncated,
    next: 'Read recommendedReadOrder in sequence; validate affectedTests after the final mutation.'
  };
}
