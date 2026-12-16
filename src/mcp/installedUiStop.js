// The authenticated registry retains the opaque session, Playwright handle
// and browser errors. Rust orders each operation and owns its result.
import { installedActionTransport } from './installedActionProtocol.ts';
import { MAX_SCREENSHOT_BYTES, MAX_SNAPSHOT_CHARS, timeoutFor } from '../computer/webPolicy.ts';

// Parse the exact existing JS input without observing the browser. Only
// fixed lexical facts reach Rust; the WHATWG URL belongs to this host.
function navigationFacts(origin,value) {
  const route = String(value ?? '').trim();
  const leadingSlash = route.startsWith('/');
  const protocolRelative = route.startsWith('//');
  const backslash = route.includes('\\');
  let resolution = 'notParsed', target, parseFailure;
  if (leadingSlash && !protocolRelative && !backslash) {
    try {
      const url = new URL(route,origin + '/');
      resolution = url.origin === origin ? 'sameOrigin' : 'otherOrigin';
      if (resolution === 'sameOrigin') target = url.href;
    } catch (error) {
      resolution = 'invalid';
      parseFailure = error;
    }
  }
  return Object.freeze({facts:Object.freeze({leadingSlash,protocolRelative,backslash,resolution}),target,parseFailure});
}

async function admittedUi(action,workspace,config,args,context,lease,interactionFacts) {
  const interact = action === 'interact', consoleRead = action === 'console', networkRead = action === 'network';
  const registration = await import('../computer/uiStopOwner.js');
  const principal = context.principal, role = installedActionTransport(principal);
  const alias = workspace.alias, work = String(context.taskId || '').trim() || null;
  const session = lease?.sessionId;
  const navigate = action === 'navigate', screenshot = action === 'screenshot';
  const viewport = action === 'viewport', snapshot = action === 'snapshot', reload = action === 'reload';
  const readTimeout = () => {
    const value = Number(args.timeoutMs);
    return Number.isFinite(value) ? value : null;
  };
  function guard(ok) {
    if (!ok) throw Object.assign(new Error('UI ' + action + ' unavailable.'),
      {code:networkRead ? 'NATIVE_UI_NETWORK_UNAVAILABLE' : consoleRead ? 'NATIVE_UI_CONSOLE_UNAVAILABLE' : interact ? 'NATIVE_UI_INTERACT_UNAVAILABLE' : navigate ? 'NATIVE_UI_NAVIGATE_UNAVAILABLE' : screenshot ? 'NATIVE_UI_SCREENSHOT_UNAVAILABLE' : reload ? 'NATIVE_UI_RELOAD_UNAVAILABLE' : snapshot ? 'NATIVE_UI_SNAPSHOT_UNAVAILABLE' : viewport ? 'NATIVE_UI_VIEWPORT_UNAVAILABLE' : 'NATIVE_UI_STOP_UNAVAILABLE',retryable:false});
  }
  guard(role && !context.isolatedExecution
    && context.authorizedWorkspaces?.includes(alias) && (!args.work_id || String(args.work_id).trim() === work)
    && args.action === action && typeof session === 'string' && session === String(args.sessionId || '').trim()
    && (viewport ? registration.uiViewport === uiViewport && typeof lease.check === 'function' && typeof lease.resize === 'function'
      : consoleRead ? registration.uiConsole === uiConsole && typeof lease.check === 'function' && typeof lease.take === 'function'
      : networkRead ? registration.uiNetwork === uiNetwork && typeof lease.check === 'function' && typeof lease.take === 'function'
      : interact ? registration.uiInteract === uiInteract && typeof lease.check === 'function'
        && typeof lease.interact === 'function' && typeof lease.checkTarget === 'function'
      : navigate ? registration.uiNavigate === uiNavigate && typeof lease.check === 'function'
        && typeof lease.origin === 'string' && typeof lease.navigate === 'function'
      : screenshot ? registration.uiScreenshot === uiScreenshot && typeof lease.check === 'function' && typeof lease.captureImage === 'function'
      : snapshot ? registration.uiSnapshot === uiSnapshot && typeof lease.check === 'function' && typeof lease.capture === 'function'
      : reload ? registration.uiReload === uiReload && typeof lease.check === 'function' && typeof lease.reload === 'function'
      : registration.uiStop === uiStop && typeof lease.joining === 'function' && typeof lease.close === 'function'));
  const {observeTaskHistoryClearRevision} = await import('../taskHistoryStorage.ts');
  const epoch = () => work ? Number(observeTaskHistoryClearRevision(config)) : null;
  const clearRevision = epoch();
  guard(!work || (Number.isSafeInteger(clearRevision) && clearRevision >= 0));
  const routeInput = navigate ? args.route : undefined;
  if (navigate) lease.check();
  const navigation = navigate ? navigationFacts(lease.origin,routeInput) : undefined;
  const entryLimit = () => {
    const limit = Number(args.maxEntries);
    return Number.isFinite(limit) ? limit : null;
  };
  const request = Object.freeze({action,workspace:alias,work_id:work,clearRevision,
    ...(consoleRead || networkRead ? {maxEntries:entryLimit(),clear:args.clear === true} : {}),
    ...(interact ? {timeoutMs:readTimeout(),interactionFacts} : navigate ? {timeoutMs:readTimeout(),routeFacts:navigation.facts} : screenshot ? {fullPage:args.fullPage === true} : viewport ? {width:args.width,height:args.height} : snapshot || reload ? {timeoutMs:readTimeout()} : {})});
  function verify() {
    context.signal?.throwIfAborted();
    guard(workspace.alias === alias && context.authorizedWorkspaces?.includes(alias)
      && context.principal === principal && installedActionTransport(principal) === role
      && clearRevision === epoch() && (String(context.taskId || '').trim() || null) === work
      && args.action === action && String(args.sessionId || '').trim() === session);
    if (consoleRead || networkRead) {
      guard(request.maxEntries === entryLimit() && request.clear === (args.clear === true));
      lease.check();
    }
    if (screenshot) {
      guard(request.fullPage === (args.fullPage === true));
      lease.check();
    }
    if (viewport) {
      guard(request.width === args.width && request.height === args.height);
      lease.check();
    }
    if (snapshot || reload || navigate || interact) {
      guard(request.timeoutMs === readTimeout() && (!navigate || args.route === routeInput));
      lease.check();
    }
  }
  verify();
  return {request,verify,guard,alias,session,navigation};
}

export async function uiStart(workspace,config,args,context,lease) {
  const registration = await import('../computer/uiStopOwner.js');
  const principal = context.principal, role = installedActionTransport(principal);
  const alias = workspace.alias, work = String(context.taskId || '').trim() || null;
  const guard = ok => {
    if (!ok) throw Object.assign(new Error('UI start unavailable.'),
      {code:'NATIVE_UI_START_UNAVAILABLE',retryable:false});
  };
  guard(role && !context.isolatedExecution && registration.uiStart === uiStart
    && context.authorizedWorkspaces?.includes(alias) && args.action === 'start');
  const {observeTaskHistoryClearRevision} = await import('../taskHistoryStorage.ts');
  const epoch = () => work ? Number(observeTaskHistoryClearRevision(config)) : null;
  const clearRevision = epoch();
  const number = value => {
    const n = Number(value);
    return Number.isFinite(n) ? n : null;
  };
  const request = Object.freeze({action:'start',workspace:alias,work_id:work,clearRevision,
    width:number(args.width),height:number(args.height),timeoutMs:number(args.timeoutMs),
    headless:args.headless !== false,allowedPortCount:lease.allowedPortCount});
  const clamp = (value,min,max,otherwise) => value === null ? otherwise : Math.min(max,Math.max(min,Math.floor(value)));
  const verify = () => {
    lease.check();
    guard(role && !context.isolatedExecution && registration.uiStart === uiStart
      && workspace.alias === alias && context.authorizedWorkspaces?.includes(alias)
      && context.principal === principal && installedActionTransport(principal) === role
      && (String(context.taskId || '').trim() || null) === work
      && (!args.work_id || String(args.work_id).trim() === work)
      && (!work || (Number.isSafeInteger(clearRevision) && clearRevision >= 0))
      && clearRevision === epoch() && args.action === 'start'
      && request.width === number(args.width) && request.height === number(args.height)
      && request.timeoutMs === number(args.timeoutMs) && request.headless === (args.headless !== false));
  };
  verify();
  const {invokeInstalledUi} = await import('./installedRustActions.ts');
  let pending, launched, atRisk = false, failure;
  const host = {
    deferStartDispatch(publish) { lease.deferDispatch(publish); },
    async exchange(message,signal) {
      const {ordinal,width,height,timeoutMs,headless} = message;
      guard(!pending && Object.keys(message).length === 5 && ordinal === 0
        && width === clamp(request.width,320,3840,1440) && height === clamp(request.height,240,2160,900)
        && timeoutMs === timeoutFor(args.timeoutMs) && headless === request.headless);
      pending = Promise.resolve().then(async () => {
        signal.throwIfAborted();
        verify();
        atRisk = true;
        try { launched = await lease.launch(width,height,headless,timeoutMs,signal); }
        catch (error) { failure = error; throw error; }
      });
      await pending;
      signal.throwIfAborted();
      verify();
      guard(launched?.viewport?.width === width && launched?.viewport?.height === height
        && Array.isArray(launched.allowedPorts) && launched.allowedPorts.length === request.allowedPortCount);
      return {ordinal:0,width,height,headless,statusCode:launched.statusCode};
    },
    async drain() { await pending?.catch(() => {}); },
    async finish(body) {
      verify();
      guard(atRisk && launched && body.ok === true && body.workspace === alias && body.action === 'start'
        && Object.keys(body).length === 5 && body.viewport?.width === launched.viewport.width
        && body.viewport?.height === launched.viewport.height && Object.keys(body.viewport).length === 2
        && body.statusCode === launched.statusCode);
      return {...body,sessionId:launched.sessionId,url:launched.url,origin:launched.origin,
        title:launched.title,browserEngine:launched.browserEngine,browserProduct:launched.browserProduct,
        allowedPorts:launched.allowedPorts,createdAt:launched.createdAt};
    }
  };
  try {
    return await invokeInstalledUi(config,request,context,host);
  } catch(error) {
    await host.drain();
    lease.check(); // Preserve caller / task cancellation over protocol failure.
    if (failure) throw failure;
    if (!atRisk) throw error;
    // The registry retains and closes an acquired browser even when this
    // owner acknowledgment is lost, and still owns any failed late cleanup.
    throw Object.assign(new Error('Unable to confirm UI startup.'),
      {code:'UI_START_OUTCOME_UNKNOWN',retryable:false});
  }
}

// A single synchronous take of existing diagnostic entries, with no
// browser operation. Only count and clear acknowledgement cross the wire.
export async function uiConsole(workspace,config,args,context,lease) {
  return takeEntries('console',workspace,config,args,context,lease);
}

export async function uiNetwork(workspace,config,args,context,lease) {
  return takeEntries('network',workspace,config,args,context,lease);
}

async function takeEntries(action,workspace,config,args,context,lease) {
  const {request,verify,guard,alias,session} = await admittedUi(action,workspace,config,args,context,lease);
  const key = action === 'network' ? 'networkEntries' : 'consoleEntries';
  let captured, limit, started = false, failure;
  const host = {
    async exchange(message,signal) {
      signal.throwIfAborted();
      verify();
      guard(!started && Object.keys(message).length === 3 && message.ordinal === 0
        && Number.isInteger(message.limit) && message.limit >= 1 && message.limit <= 200
        && message.clear === request.clear);
      limit = message.limit;
      started = true;
      try { captured = lease.take(limit,message.clear); }
      catch (error) { failure = error; throw error; }
      verify();
      guard(typeof captured?.url === 'string' && Array.isArray(captured[key])
        && captured[key].length <= limit);
      return {ordinal:0,count:captured[key].length,cleared:message.clear};
    },
    // The buffer take is synchronous; no browser command can remain queued.
    async drain() {},
    async finish(body) {
      verify();
      guard(started && captured && Object.keys(body).length === 5
        && body.ok === true && body.workspace === alias && body.action === action
        && body.cleared === request.clear && body.count === captured[key].length && body.count <= limit);
      return {...body,sessionId:session,url:captured.url,[key]:captured[key]};
    }
  };
  const {invokeInstalledUi} = await import('./installedRustActions.ts');
  try {
    return await invokeInstalledUi(config,request,context,host);
  } catch (error) {
    if (failure) throw failure;
    if (!started || !request.clear) throw error;
    throw Object.assign(new Error('Unable to confirm UI ' + action + ' clear.'),
      {code:action === 'network' ? 'UI_NETWORK_OUTCOME_UNKNOWN' : 'UI_CONSOLE_OUTCOME_UNKNOWN',retryable:false});
  }
}

export async function uiViewport(workspace,config,args,context,lease) {
  const {request,verify,guard,alias,session} = await admittedUi('viewport',workspace,config,args,context,lease);
  const {invokeInstalledUi} = await import('./installedRustActions.ts');
  let pending, measured, atRisk = false, failure;
  const host = {
    async exchange(message,signal) {
      const {width,height} = message;
      guard(!pending && message.ordinal === 0 && Object.keys(message).length === 3
        && Number.isInteger(width) && width >= 320 && width <= 3840 && width === Math.floor(request.width)
        && Number.isInteger(height) && height >= 240 && height <= 2160 && height === Math.floor(request.height));
      pending = Promise.resolve().then(async () => {
        signal.throwIfAborted();
        verify();
        atRisk = true;
        try { measured = await lease.resize({width,height}); }
        catch (error) { failure = error; throw error; }
      });
      await pending;
      signal.throwIfAborted();
      verify();
      guard(measured?.viewport?.width === width && measured?.viewport?.height === height
        && typeof measured?.url === 'string');
      return {ordinal:0,width:measured.viewport.width,height:measured.viewport.height};
    },
    async drain() { await pending?.catch(() => {}); },
    async finish(body) {
      verify();
      guard(atRisk && measured && body.ok === true && body.workspace === alias && body.action === 'viewport'
        && Object.keys(body).length === 4 && body.viewport?.width === measured.viewport.width
        && body.viewport?.height === measured.viewport.height && Object.keys(body.viewport).length === 2);
      return {...body,sessionId:session,url:measured.url};
    }
  };
  try {
    return await invokeInstalledUi(config,request,context,host);
  } catch (error) {
    await host.drain();
    if (failure) throw failure;
    if (!atRisk) throw error;
    throw Object.assign(new Error('Unable to confirm UI viewport.'),
      {code:'UI_VIEWPORT_OUTCOME_UNKNOWN',retryable:false});
  }
}

export async function uiStop(workspace,config,args,context,lease) {
  const {request,verify,guard,alias,session} = await admittedUi('stop',workspace,config,args,context,lease);
  let phase = 0, joining, pending, failure, atRisk = false;
  const host = {
    async exchange(message,signal) {
      guard(Object.keys(message).length === 2 && message.ordinal === phase);
      signal.throwIfAborted();
      verify();
      if (phase === 0) {
        guard(message.kind === 'observe');
        joining = lease.joining();
        phase = 1;
        return {ordinal:0,kind:joining ? 'closing' : 'open'};
      }
      guard(phase === 1 && message.kind === (joining ? 'join' : 'close'));
      phase = 2;
      pending = Promise.resolve().then(() => {
        signal.throwIfAborted();
        verify();
        atRisk = true;
        return lease.close();
      }).then(() => 'closed', error => {
        if (!atRisk) throw error;
        failure = error instanceof Error ? error.message : String(error || 'unknown error');
        return 'failed';
      });
      const kind = await pending;
      signal.throwIfAborted();
      verify();
      phase = 3;
      return {ordinal:1,kind};
    },
    async drain() { await pending; },
    async finish(body) {
      verify();
      guard(phase === 3 && Object.keys(body).length === 4 && body.workspace === alias && body.action === 'stop');
      if (failure !== undefined) {
        guard(body.ok === false && body.closeFailed === true);
        const {ok,workspace,action} = body;
        return {ok,workspace,action,sessionId:session,error:failure};
      }
      guard(body.ok === true && body.status === 'stopped');
      return {...body,sessionId:session};
    }
  };
  const {invokeInstalledUi} = await import('./installedRustActions.ts');
  try {
    return await invokeInstalledUi(config,request,context,host);
  } catch (error) {
    if (!atRisk) throw error;
    await host.drain();
    throw Object.assign(new Error('Unable to confirm UI session teardown.'),
      {code:'UI_STOP_OUTCOME_UNKNOWN',retryable:false});
  }
}

/** Rust selects the bounded read and owns the public length and truncation.
 * The attributed Playwright page, YAML, title, URL and JS string stay here. */
export async function uiSnapshot(workspace,config,args,context,lease) {
  const {request,verify,guard,alias,session} = await admittedUi('snapshot',workspace,config,args,context,lease);
  const {invokeInstalledUi} = await import('./installedRustActions.ts');
  let pending, captured, failure;
  const host = {
    async exchange(message,signal) {
      const {timeoutMs,maxUnits} = message;
      guard(!pending && Object.keys(message).length === 3 && message.ordinal === 0
        && timeoutMs === timeoutFor(args.timeoutMs) && maxUnits === MAX_SNAPSHOT_CHARS + 1);
      pending = Promise.resolve().then(async () => {
        signal.throwIfAborted();
        verify();
        try { captured = await lease.capture(timeoutMs,maxUnits); }
        catch (error) { failure = error; throw error; }
      });
      await pending;
      signal.throwIfAborted();
      verify();
      guard(typeof captured?.prefix === 'string' && captured.prefix.length <= maxUnits
        && typeof captured.title === 'string' && typeof captured.url === 'string');
      return {ordinal:0,units:captured.prefix.length};
    },
    async drain() { await pending?.catch(() => {}); },
    async finish(body) {
      verify();
      return projectUiSnapshot(body,alias,session,captured);
    }
  };
  try { return await invokeInstalledUi(config,request,context,host); }
  catch (error) {
    await host.drain();
    if (failure) throw failure;
    throw error;
  }
}

// Reattach only data from the same verified host capture; no client input.
export function projectUiSnapshot(body,alias,session,captured) {
  const length = captured?.prefix.length;
  if (!(captured && Object.keys(body).length === 6 && body.ok === true
    && body.workspace === alias && body.action === 'snapshot'
    && body.units === Math.min(length,MAX_SNAPSHOT_CHARS)
    && body.truncated === (length > MAX_SNAPSHOT_CHARS)
    && body.suffix === (body.truncated ? '\n[truncated]' : ''))) {
    throw Object.assign(new Error('UI snapshot unavailable.'),
      {code:'NATIVE_UI_SNAPSHOT_UNAVAILABLE',retryable:false});
  }
  // Slice in JS code units, including a possible unpaired surrogate at
  // the limit, exactly as the former public formatter did.
  return {ok:body.ok,workspace:body.workspace,action:body.action,sessionId:session,
    url:captured.url,title:captured.title,snapshot:captured.prefix.slice(0,body.units) + body.suffix,
    truncated:body.truncated};
}

// A side-effecting refresh of the one attributed page. No target URL, title,
// session identifier, or browser handle is in the Rust exchange.
export async function uiReload(workspace,config,args,context,lease) {
  const {request,verify,guard,alias,session} = await admittedUi('reload',workspace,config,args,context,lease);
  const {invokeInstalledUi} = await import('./installedRustActions.ts');
  let pending, observed, failure, atRisk = false;
  const host = {
    async exchange(message,signal) {
      const {timeoutMs} = message;
      guard(!pending && Object.keys(message).length === 2 && message.ordinal === 0
        && timeoutMs === timeoutFor(args.timeoutMs));
      pending = Promise.resolve().then(async () => {
        signal.throwIfAborted();
        verify();
        atRisk = true;
        try { observed = await lease.reload(timeoutMs); }
        catch (error) { failure = error; throw error; }
      });
      await pending;
      signal.throwIfAborted();
      verify();
      guard(typeof observed?.url === 'string' && typeof observed.title === 'string'
        && (observed.statusCode === null || (Number.isInteger(observed.statusCode)
          && observed.statusCode >= 0 && observed.statusCode <= 65535)));
      return {ordinal:0,statusCode:observed.statusCode};
    },
    async drain() { await pending?.catch(() => {}); },
    async finish(body) {
      verify();
      guard(atRisk && observed && Object.keys(body).length === 4 && body.ok === true
        && body.action === 'reload' && body.workspace === alias && body.statusCode === observed.statusCode);
      return {...body,sessionId:session,url:observed.url,title:observed.title};
    }
  };
  try { return await invokeInstalledUi(config,request,context,host); }
  catch (error) {
    await host.drain();
    if (failure) throw failure;
    if (!atRisk) throw error;
    throw Object.assign(new Error('Unable to confirm UI reload.'),
      {code:'UI_RELOAD_OUTCOME_UNKNOWN',retryable:false});
  }
}

// Rust admits exactly one existing Page screenshot and owns its numeric
// receipt. Image bytes and all page/session data remain with the host.
export async function uiScreenshot(workspace,config,args,context,lease) {
  const {request,verify,guard,alias,session} = await admittedUi('screenshot',workspace,config,args,context,lease);
  const {invokeInstalledUi} = await import('./installedRustActions.ts');
  let pending, captured, measured, failure;
  const dimension = n => Number.isSafeInteger(n) && n > 0 && n <= 0xffffffff;
  const host = {
    async exchange(message,signal) {
      const {fullPage} = message;
      guard(!pending && Object.keys(message).length === 2 && message.ordinal === 0
        && fullPage === request.fullPage);
      pending = Promise.resolve().then(async () => {
        signal.throwIfAborted();
        verify();
        try { captured = await lease.captureImage(fullPage); }
        catch (error) { failure = error; throw error; }
      });
      await pending;
      signal.throwIfAborted();
      verify();
      const image = captured?.image, viewport = captured?.viewport;
      guard(typeof captured?.url === 'string' && typeof captured.title === 'string'
        && image?.mimeType === 'image/png' && typeof image.data === 'string'
        && image.fullPage === fullPage && Number.isSafeInteger(image.bytes)
        && image.bytes > 0 && image.bytes <= MAX_SCREENSHOT_BYTES
        && Buffer.byteLength(image.data,'base64') === image.bytes
        && [image.width,image.height,viewport?.width,viewport?.height].every(dimension));
      measured = Object.freeze({ordinal:0,fullPage,bytes:image.bytes,
        width:image.width,height:image.height,viewportWidth:viewport.width,viewportHeight:viewport.height});
      return measured;
    },
    async drain() { await pending?.catch(() => {}); },
    async finish(body) {
      verify();
      const image = body.image, viewport = body.viewport;
      guard(measured && Object.keys(body).length === 5 && body.ok === true
        && body.action === 'screenshot' && body.workspace === alias
        && image && Object.keys(image).length === 5 && image.fullPage === measured.fullPage
        && image.mimeType === 'image/png' && image.bytes === measured.bytes
        && image.width === measured.width && image.height === measured.height
        && viewport && Object.keys(viewport).length === 2
        && viewport.width === measured.viewportWidth && viewport.height === measured.viewportHeight);
      return {...body,sessionId:session,url:captured.url,title:captured.title,
        image:{...image,data:captured.image.data}};
    }
  };
  try { return await invokeInstalledUi(config,request,context,host); }
  catch (error) {
    await host.drain();
    if (failure) throw failure;
    throw error;
  }
}

// A single owned Page navigation. This host only supplies lexical facts,
// keeps the target and sanitized display data, and enforces its own lease.
export async function uiNavigate(workspace,config,args,context,lease) {
  const {request,verify,guard,alias,session,navigation} = await admittedUi('navigate',workspace,config,args,context,lease);
  const {invokeInstalledUi} = await import('./installedRustActions.ts');
  let pending, observed, failure, atRisk = false;
  const host = {
    async exchange(message,signal) {
      const {timeoutMs} = message;
      guard(!pending && Object.keys(message).length === 2 && message.ordinal === 0
        && timeoutMs === timeoutFor(args.timeoutMs) && typeof navigation.target === 'string');
      pending = Promise.resolve().then(async () => {
        signal.throwIfAborted();
        verify();
        atRisk = true;
        try { observed = await lease.navigate(navigation.target,timeoutMs); }
        catch (error) { failure = error; throw error; }
      });
      await pending;
      signal.throwIfAborted();
      verify();
      guard(typeof observed?.url === 'string' && typeof observed.title === 'string'
        && (observed.statusCode === null || (Number.isInteger(observed.statusCode)
          && observed.statusCode >= 0 && observed.statusCode <= 65535)));
      return {ordinal:0,statusCode:observed.statusCode};
    },
    async drain() { await pending?.catch(() => {}); },
    async finish(body) {
      verify();
      guard(atRisk && observed && Object.keys(body).length === 4 && body.ok === true
        && body.action === 'navigate' && body.workspace === alias && body.statusCode === observed.statusCode);
      return {...body,sessionId:session,url:observed.url,title:observed.title};
    }
  };
  try { return await invokeInstalledUi(config,request,context,host); }
  catch (error) {
    await host.drain();
    if (failure) throw failure;
    if (!atRisk) {
      // Restore stock argument errors from the fixed Rust decision codes,
      // not from any raw route or child message.
      switch (error?.code) {
        case 'UI_NAVIGATE_ROUTE_LOCAL_PATH': verify(); throw new Error("UI route must be a local path beginning with '/'.", {cause:error});
        case 'UI_NAVIGATE_ROUTE_PROTOCOL_RELATIVE': verify(); throw new Error('Protocol-relative UI routes are not accepted.', {cause:error});
        case 'UI_NAVIGATE_ROUTE_BACKSLASH': verify(); throw new Error('Backslashes are not accepted in UI routes.', {cause:error});
        case 'UI_NAVIGATE_ROUTE_ORIGIN': verify(); throw new Error('UI route escaped the configured local origin.', {cause:error});
        case 'UI_NAVIGATE_ROUTE_INVALID_URL':
          verify();
          guard(navigation.parseFailure instanceof TypeError);
          throw navigation.parseFailure;
        default: throw error;
      }
    }
    throw Object.assign(new Error('Unable to confirm UI navigation.'),
      {code:'UI_NAVIGATE_OUTCOME_UNKNOWN',retryable:false});
  }
}

// Only closed operation facts cross the private channel. Keep locators, page
// data and verbatim text/keys in this single authenticated registry turn.
export async function uiInteract(workspace,config,args,context,lease) {
  const {interaction,input,key,selectValue,state} = args;
  const target = Object.freeze({...args.target});
  const facts = Object.freeze({interaction,by:target.by,
    keyPresent:interaction === 'press' && Boolean(String(key || '').trim()),
    selectionPresent:interaction === 'select' && selectValue != null,
    state:interaction === 'wait' ? state ?? null : null});
  const {request,verify,guard,alias,session} = await admittedUi('interact',workspace,config,args,context,lease,facts);
  function check() {
    verify();
    guard(!context.isolatedExecution && (!args.work_id || String(args.work_id).trim() === request.work_id)
      && args.interaction === interaction && args.input === input && args.key === key
      && args.selectValue === selectValue && args.state === state
      && ['click','fill','press','select','hover','wait'].includes(interaction)
      && ['role','text','label','placeholder','testid','css'].includes(target.by)
      && (facts.state === null || ['visible','hidden','attached','detached'].includes(facts.state))
      && args.target && typeof target.value === 'string' && target.value.length > 0
      && Object.keys(args.target).length === Object.keys(target).length
      && Object.keys(target).every(k => ['by','value','name','index','exact'].includes(k) && args.target[k] === target[k]));
  }
  check();
  const {invokeInstalledUi} = await import('./installedRustActions.ts');
  let pending, observed, failure, atRisk = false;
  const host = {
    checkInteraction:check,
    async exchange(message,signal) {
      const {ordinal,interaction:verb,by,timeoutMs,state:waitState} = message;
      guard(!pending && Object.keys(message).length === 5 && ordinal === 0
        && verb === interaction && by === target.by && timeoutMs === timeoutFor(args.timeoutMs)
        && waitState === (verb === 'wait' ? state ?? 'visible' : null)
        && (verb !== 'press' || facts.keyPresent) && (verb !== 'select' || facts.selectionPresent));
      pending = Promise.resolve().then(async () => {
        signal.throwIfAborted();
        check();
        atRisk = true;
        try {
          observed = await lease.interact({interaction:verb,target,input,key,selectValue,state:waitState},timeoutMs);
        } catch (error) { failure = error; throw error; }
      });
      await pending;
      signal.throwIfAborted();
      check();
      guard(observed?.interaction === verb && observed.target?.by === by && observed.target.value === target.value
        && typeof observed.url === 'string' && typeof observed.title === 'string');
      return {ordinal,interaction:verb,by,timeoutMs,state:waitState};
    },
    async drain() { await pending?.catch(() => {}); },
    async finish(body) {
      check();
      guard(atRisk && observed && Object.keys(body).length === 4 && body.ok === true
        && body.action === 'interact' && body.workspace === alias && body.interaction === interaction);
      return {...body,sessionId:session,url:observed.url,title:observed.title,target:observed.target};
    }
  };
  try { return await invokeInstalledUi(config,request,context,host); }
  catch (error) {
    await host.drain();
    if (failure) throw failure;
    if (!atRisk) {
      if (error?.code === 'UI_INTERACT_KEY_REQUIRED' || error?.code === 'UI_INTERACT_SELECT_REQUIRED') {
        check();
        // Keep the stock locator error ahead of the missing operand error.
        lease.checkTarget(target);
        throw new Error(error.code === 'UI_INTERACT_KEY_REQUIRED' ? 'UI interact press requires key.'
          : 'UI interact select requires selectValue.', {cause:error});
      }
      throw error;
    }
    throw Object.assign(new Error('Unable to confirm UI interaction.'),
      {code:'UI_INTERACT_OUTCOME_UNKNOWN',retryable:false});
  }
}
