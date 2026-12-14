// One owner-held Audit turn. All graph pages, per-source freshness and
// primary readiness come from the same indexed observation. There is no
// second public Inspect, second graph query or diagnostic execution.
import { architectureTurn } from './installedInspectArchitecture.js';
import { inspectScope, readinessTurn, requireTurn } from './installedInspectReadiness.js';

export async function inspectAudit(workspace,config,args,context,observe) {
  const registration = await import('../repository/intelligence/publicAudit.js');
  requireTurn(registration.inspectAudit === inspectAudit && args.action === 'audit' && typeof observe === 'function');
  const scope = await inspectScope(workspace,config,args,context);
  const graph = architectureTurn({workspace,args,observe,...scope});
  let pages, readiness, ordinal, source = 0;
  const host = {
    async exchange(message,signal) {
      signal.throwIfAborted();
      if (!pages) {
        const result = await graph.exchange(message,signal);
        if (result.observation.kind === 'sealed') {
          pages = graph.observed();
          ordinal = result.ordinal + 1;
        }
        return result;
      }
      if (source < pages.length) {
        requireTurn(Object.keys(message).length === 2 && message.ordinal === ordinal && message.auditSource === source);
        scope.verify();
        const index = pages[source].index;
        return {ordinal:ordinal++,observation:{source:source++,generation:index.generation,
          stale:Boolean(index.stale),backgroundRefresh:Boolean(index.backgroundRefresh)}};
      }
      readiness ??= readinessTurn({...scope,start:ordinal,audit:true,observe:async () => pages[0]});
      return readiness.exchange(message,signal);
    },
    async drain() {
      try { await graph.drain(); } finally { await readiness?.drain(); }
    },
    async finish(body) {
      scope.verify();
      if (!pages) {
        requireTurn(body.ok === false && body.failed === true);
        return graph.finish(body);
      }
      requireTurn(readiness && body.ok === true && body.action === 'audit' && body.workspace === scope.alias
        && typeof body.next === 'string' && body.readiness?.index === pages[0].index.generation);
      const data = await graph.finish(body.graph);
      const reports = pages.length === 1 ? [data.architecture] : data.architecture.sources;
      requireTurn(data.architecture.strategy === (pages.length === 1 ? 'audit-fast' : 'multi-source-audit-fast')
        && reports.every((report,i) => report.strategy === 'audit-fast'
        && report.stale === Boolean(pages[i].index.stale)
        && report.backgroundRefresh === Boolean(pages[i].index.backgroundRefresh)));
      return {...data,action:body.action,readiness:await readiness.finish(body.readiness),next:body.next};
    }
  };
  const {invokeInstalledInspect} = await import('./installedRustActions.ts');
  return invokeInstalledInspect(config,scope.request,context,host);
}
