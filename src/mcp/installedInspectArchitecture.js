// The admitted worker retains repository paths, package hints, peer snapshots
// and generations. Rust receives bounded graph facts and chooses every ordinal.
import { basenameWithoutExtension, communityName, isExecutableLanguage, moduleForPath } from '../repository/intelligence/architecture.js';
import { qualifyModuleName } from '../repository/intelligence/service.js';
import { qualifyWorkspaceSourcePath, workspaceSourceEntries } from '../workspaceSources.js';
import { inspectScope, requireTurn } from './installedInspectReadiness.js';

const FILES = 48, EDGES = 256, LABELS = 128;

// Preserve the host's ICU equality classes, including canonical equivalents.
// Default sort and localeCompare are deliberately different in the public API.
function classes(values) {
  const result = new Map();
  let previous, code = 0;
  for (const value of [...new Set(values)].sort((a,b) => a.localeCompare(b))) {
    if (previous !== undefined && previous.localeCompare(value)) ++code;
    result.set(value,code);
    previous = value;
  }
  return result;
}

function pagesFor(observed,workspace,alias,action) {
  const sources = workspaceSourceEntries(workspace);
  requireTurn(Array.isArray(observed) && observed.length === sources.length);
  const pages = observed.map(({source,result},i) => {
    const entry = sources[i];
    requireTurn(entry.number === source && result?.ok === true && result.workspace === alias && result.action === action
      && Number.isSafeInteger(result.index?.generation) && result.index.generation > 0);
    const {files,edges,totalFileCount,edgeTruncated} = result.graph;
    requireTurn(Number.isSafeInteger(totalFileCount) && totalFileCount >= 0 && typeof edgeTruncated === 'boolean'
      && files.length === Math.min(totalFileCount,5000) && edges.length <= 20000
      && files.every(row => Number.isSafeInteger(row.id) && row.id > 0 && typeof row.path === 'string' && row.path
        && typeof row.language === 'string'));
    const ids = new Map(files.map(({id},j) => [id,j]));
    requireTurn(ids.size === files.length);
    const orders = new Map([...ids.keys()].sort((a,b) => a-b).map((id,j) => [id,j]));
    const modules = [...new Set(files.map(file => moduleForPath(file.path)))].sort();
    const languages = [...new Set(files.map(file => file.language))].sort();
    const moduleIds = new Map(modules.map((name,j) => [name,j]));
    const languageIds = new Map(languages.map((lang,j) => [lang,j]));
    const moduleClasses = classes(modules), languageClasses = classes(languages);
    const local = classes(files.map(file => file.path));
    const display = files.map(row => sources.length === 1 ? row.path : qualifyWorkspaceSourcePath(entry,row.path));
    const facts = files.map(row => {
      const name = moduleForPath(row.path), leaf = basenameWithoutExtension(row.path);
      return {order:orders.get(row.id),local:local.get(row.path),module:moduleIds.get(name),moduleClass:moduleClasses.get(name),
        language:languageIds.get(row.language),languageClass:languageClasses.get(row.language),test:row.test,
        symbols:row.symbolCount,incoming:row.incoming,outgoing:row.outgoing,routes:row.routeCount,links:row.testLinks,
        executable:isExecutableLanguage(row.language),explicit:row.explicit,root:!row.path.includes('/'),
        directory:/^(?:bin|cmd|scripts?|electron)\//.test(row.path),
        leaf:/^(?:main|server|cli|worker|bootstrap|start|app|index)$/.test(leaf) ? leaf : ''};
    });
    const links = edges.map(({source:from,target,type}) => {
      requireTurn(ids.has(from) && (target === null || ids.has(target)) && /^[A-Z_]{1,48}$/.test(type));
      return [ids.get(from),target === null ? null : ids.get(target),type];
    });
    return {entry,result,modules,languages,files,display,facts,links,labels:[],names:[]};
  });
  const global = classes(pages.flatMap(page => page.display));
  for (const page of pages) page.facts.forEach((fact,i) => {fact.global = global.get(page.display[i]);});
  return pages;
}

function itemAt(items,i) {
  requireTurn(Number.isSafeInteger(i) && i >= 0 && i < items.length);
  return items[i];
}

function shape(value,fields) {
  const names = fields.split(' ');
  requireTurn(value && typeof value === 'object' && Object.keys(value).length === names.length
    && names.every(name => Object.hasOwn(value,name)));
}

function render(body,pages,audit) {
  shape(body,'ok workspace action index architecture relationshipTypes modules entryPoints hotspots layers cycles communities summary truncated next intelligence');
  shape(body.intelligence,'mode primary supporting authority fallbackUsed');
  shape(body.summary,'files analyzedFiles edges modules cycles communities entryPoints hotspots');
  const metrics = 'strategy totalFileCount analyzedFileCount analyzedEdgeCount maxNodes maxEdges truncated';
  const sourceMetrics = audit ? metrics + ' stale backgroundRefresh' : metrics;
  shape(body.architecture,pages.length > 1 ? metrics + ' sources' : sourceMetrics);
  requireTurn(body.intelligence.mode === 'native' && body.intelligence.authority === 'repository-structural'
    && Array.isArray(body.intelligence.supporting) && body.intelligence.supporting.length === 0
    && Object.values(body.summary).every(value => Number.isSafeInteger(value) && value >= 0)
    && Object.entries(body.relationshipTypes).every(([kind,count]) =>
      /^[A-Z_]{1,48}$/.test(kind) && Number.isSafeInteger(count) && count > 0));
  requireTurn(body.ok === true && body.action === 'architecture'
    && Array.isArray(body.index) && body.index.length === pages.length
    && pages.every(({result},i) => body.index[i] === result.index.generation)
    && body.intelligence?.primary === 'relai-native' && body.intelligence.fallbackUsed === false
    && typeof body.next === 'string' && typeof body.truncated === 'boolean');
  const multi = pages.length > 1;
  const index = multi ? {sources:pages.map(({entry,result}) => ({source:entry.number,metadata:result.index}))}
    : pages[0].result.index;
  const {sources,...architecture} = body.architecture;
  if (multi) {
    requireTurn(Array.isArray(sources) && sources.length === pages.length);
    architecture.sources = sources.map((record,i) => {
      const {entry} = pages[i];
      shape(record,sourceMetrics + ' source');
      requireTurn(record.source === entry.number);
      return {...record,root:entry.root};
    });
  } else requireTurn(!sources);
  architecture.crossWorkspace = pages[0].result.crossWorkspace;
  const refs = (rows,fields,expand) => rows.map(({source,...row}) => {
    shape(row,fields);
    return expand(row,itemAt(pages,source));
  });
  const moduleName = (page,i) => qualifyModuleName(page.entry,itemAt(page.modules,i));
  const groups = (rows,fields) => refs(rows,fields,(row,page) => ({...row,modules:row.modules.map(i => moduleName(page,i))}));
  const paths = (rows,fields) => refs(rows,fields,({slot,...row},page) => ({...row,path:itemAt(page.display,slot),
    language:itemAt(page.files,slot).language}));
  return {...body,index,architecture,
    modules:refs(body.modules,'name fileCount symbolCount testFileCount incoming outgoing internalEdges externalEdges languages representativeFiles',
      (row,page) => ({...row,name:moduleName(page,row.name),
      languages:Object.fromEntries(row.languages.map(([i,n]) => [itemAt(page.languages,i),n])),
      // Stock qualifies community members, not module representativeFiles.
      representativeFiles:row.representativeFiles.map(i => itemAt(page.files,i).path)})),
    entryPoints:paths(body.entryPoints,'slot score incoming outgoing reasons'),
    hotspots:paths(body.hotspots,'slot score test incoming outgoing symbolCount routeCount testLinks'),
    layers:groups(body.layers,'depth role modules'),cycles:groups(body.cycles,'size modules'),
    communities:refs(body.communities,'name fileCount files languages',(row,page) => ({...row,name:qualifyModuleName(page.entry,itemAt(page.names,row.name)),
      languages:row.languages.map(i => itemAt(page.languages,i)),files:row.files.map(i => itemAt(page.display,i))}))};
}

export function architectureTurn({workspace,args,request,alias,verify,observe}) {
  const count = request.secondaryIdentities.length + 1;
  const limit = Math.floor(request.maxResults ?? 200);
  const cancel = new AbortController();
  let pages,failed,pending,sealed = false,source = 0,offset = 0,next = 0,phase = 'begin';

  async function exchange(message,signal) {
    const {ordinal,kind} = message;
    requireTurn(!failed && !sealed && ordinal === next++);
    signal.throwIfAborted();
    verify();
    if (source === count) {
      requireTurn(kind === 'seal' && Object.keys(message).length === 2);
      sealed = true;
      return {kind:'sealed'};
    }
    requireTurn(source === message.source && kind === phase);
    if (kind === 'begin') {
      requireTurn(message.limit === limit && Object.keys(message).length === 4);
      if (!ordinal) {
        const observed = await observe({maxResults:limit,maxFiles:args.maxFiles,refresh:args.refresh},
          AbortSignal.any([signal,cancel.signal]));
        signal.throwIfAborted();
        verify();
        pages = pagesFor(observed,workspace,alias,args.action);
        requireTurn(pages.length === count);
      }
      const {result,facts,links} = pages[source];
      const {totalFileCount,edgeTruncated} = result.graph;
      phase = facts.length ? 'files' : 'labels';
      return {kind:'graph',generation:result.index.generation,total:totalFileCount,
        nodes:facts.length,edges:links.length,truncated:edgeTruncated};
    }
    const page = pages[source];
    requireTurn(message.offset === offset);
    if (kind === 'files' || kind === 'edges') {
      requireTurn(Object.keys(message).length === 4);
      const rows = kind === 'files' ? page.facts : page.links;
      const chunk = rows.slice(offset,offset+(kind === 'files' ? FILES : EDGES));
      offset += chunk.length;
      if (offset === rows.length) {
        phase = kind === 'files' && page.links.length ? 'edges' : 'labels';
        offset = 0;
      }
      return {kind,rows:chunk};
    }
    const {labels} = message;
    requireTurn(kind === 'labels' && Object.keys(message).length === 5 && Array.isArray(labels)
      && labels.length === Math.min(LABELS,page.files.length-offset));
    for (const slot of labels) {
      itemAt(page.files,slot);
      page.labels.push(slot);
    }
    offset += labels.length;
    if (offset < page.files.length) return {kind:'continue'};
    // Membership is already fixed by Rust. Only path-prefix display labels
    // and the service ICU tie classes for those names are computed here.
    const groups = new Map();
    page.labels.forEach((slot,i) => {
      if (!groups.has(slot)) groups.set(slot,[]);
      groups.get(slot).push(page.files[i].path);
    });
    page.names = [...groups.values()].filter(group => group.length > 1).map(communityName);
    const ranks = classes(page.names);
    ++source;
    offset = 0;
    phase = 'begin';
    return {kind:'names',classes:page.names.map(name => ranks.get(name))};
  }
  return {
    async exchange(message,signal) {
      pending = exchange(message,signal).catch(error => {
        signal.throwIfAborted();
        failed = error;
        return {kind:'failed'};
      });
      return {ordinal:message.ordinal,observation:await pending};
    },
    async drain() {
      cancel.abort();
      await pending;
    },
    observed() {
      requireTurn(sealed && !failed);
      return pages.map(({result}) => result);
    },
    async finish(body) {
      verify();
      requireTurn(body.workspace === alias);
      if (failed) {
        requireTurn(body.ok === false && body.failed === true);
        throw failed;
      }
      requireTurn(sealed);
      return render(body,pages,args.action === 'audit');
    }
  };
}

export async function inspectArchitecture(workspace,config,args,context,observe) {
  const registration = await import('../repository/intelligence/publicArchitecture.js');
  requireTurn(registration.inspectArchitecture === inspectArchitecture && args.action === 'architecture'
    && typeof observe === 'function');
  const scope = await inspectScope(workspace,config,args,context);
  const {invokeInstalledInspect} = await import('./installedRustActions.ts');
  return invokeInstalledInspect(config,scope.request,context,architectureTurn({workspace,args,observe,...scope}));
}
