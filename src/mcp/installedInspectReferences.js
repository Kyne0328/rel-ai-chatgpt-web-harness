// The existing provider/worker own display records, never the public query.
// A private References request can neither choose another path nor run a
// second provider lookup. Rust sees only typed facts and equality slots.
import { repositoryIntelligence } from '../repository/intelligence/service.js';
import { inspectScope, requireTurn } from './installedInspectReadiness.js';
import { symbolObservationTurn } from './installedInspectSymbol.js';
import { inspectLocationTurn, providerEvidence } from './installedInspectHover.js';

const PAGE = 1024;

export async function inspectReferences(workspace,config,args,context,{observe,options}) {
  const registration = await import('../repository/intelligence/publicReferences.js');
  requireTurn(registration.inspectReferences === inspectReferences && args.action === 'references'
    && (!args.symbol || (typeof args.symbol === 'string' && args.symbol.length <= 512))
    && typeof observe === 'function');
  const {request,verify,alias} = await inspectScope(workspace,config,args,context);
  const indexed = request.symbol ? symbolObservationTurn(args,request,verify,alias,
    (query,signal) => repositoryIntelligence.symbolFacts(workspace,config,{...query,path:args.path},
      {...options,signal})) : null;
  let locations;
  let offset = 0;
  const ids = new Map();
  const location = inspectLocationTurn({args,request,verify,alias,observe,symbolTurn:null,
    project(observation,provider) {
      locations = provider.available ? provider.result : [];
      requireTurn(Array.isArray(locations));
      return {...observation,locations:locations.length};
    },
    finish(body,provider) {
      requireTurn(provider && offset === locations?.length);
      const intelligence = providerEvidence(body.intelligence,provider);
      if (body.ok === false) {
        requireTurn(!provider.available && intelligence.primary === 'none'
          && intelligence.fallbackUsed && typeof body.error === 'string');
        return {ok:false,error:body.error === 'provider-detail' ? provider.error || provider.reason : body.error,intelligence};
      }
      requireTurn(body.ok === true && body.action === 'references' && provider.available
        && intelligence.primary === provider.provider && intelligence.authority === 'language-server'
        && !intelligence.fallbackUsed && Array.isArray(body.items) && body.items.length === ids.size
        && body.matchCount === body.items.length && body.referenceCount === body.matchCount
        && body.callCount === 0 && body.truncated === false);
      let prior = -1;
      const items = body.items.map(index => {
        requireTurn(Number.isSafeInteger(index) && index > prior && index < locations.length);
        prior = index;
        return locations[index];
      });
      return {ok:true,workspace:alias,action:body.action,items,matchCount:body.matchCount,
        referenceCount:body.referenceCount,callCount:body.callCount,truncated:body.truncated,intelligence};
    }
  });
  const host = {
    async exchange(query,signal) {
      if (Object.hasOwn(query,'symbol')) {
        requireTurn(indexed);
        return indexed.exchange(query,signal);
      }
      requireTurn(!indexed && request.location);
      if (Object.hasOwn(query,'anchor')) return location.exchange(query,signal);
      signal.throwIfAborted();
      verify();
      requireTurn(locations && offset < locations.length && Object.keys(query).length === 2
        && query.ordinal === 1 + offset / PAGE && query.offset === offset);
      // Intern every normalized row, including duplicates; the owner
      // chooses first occurrences and the untruncated output window.
      const keys = locations.slice(offset,offset + PAGE).map(item => {
        const key = `${item.path}:${item.line}:${item.column || 0}`;
        if (!ids.has(key)) ids.set(key,ids.size);
        return ids.get(key);
      });
      offset += keys.length;
      return {ordinal:query.ordinal,observation:{keys}};
    },
    drain:() => Promise.all([indexed?.drain(),location.drain()]),
    finish:body => indexed ? indexed.finish(body) : location.finish(body)
  };
  const {invokeInstalledInspect} = await import('./installedRustActions.ts');
  return invokeInstalledInspect(config,request,context,host);
}
