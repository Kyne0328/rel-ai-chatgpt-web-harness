// The Browser Runtime retains the authorized tab and PNG bytes. Only the
// one-shot ordinal and numeric PNG receipt cross the installed action pipe.
import { MAX_SCREENSHOT_BYTES } from '../computer/webPolicy.ts';
import { installedActionTransport } from './installedActionProtocol.ts';

const PNG_HEADER = Buffer.from('89504e470d0a1a0a0000000d49484452','hex');

function guard(ok) {
  if (!ok) throw Object.assign(new Error('Browser screenshot unavailable.'),
    {code:'NATIVE_BROWSER_SCREENSHOT_UNAVAILABLE',retryable:false});
}

export async function browserScreenshot(workspace,config,args,context,lease) {
  const [registration,{invokeInstalledBrowserScreenshot},{observeTaskHistoryClearRevision}] = await Promise.all([
    import('../browser/screenshotOwner.js'),import('./installedRustActions.ts'),import('../taskHistoryStorage.ts')
  ]);
  const principal = context.principal, role = installedActionTransport(principal);
  const alias = workspace.alias, work = String(context.taskId || '').trim() || null;
  const session = args.sessionId, tab = args.tabId, fullPage = args.fullPage === true;
  const epoch = () => work ? Number(observeTaskHistoryClearRevision(config)) : null;
  const matches = () => registration.browserScreenshot === browserScreenshot && role && !context.isolatedExecution
    && args.action === 'screenshot' && args.sessionId === session && args.tabId === tab
    && (args.fullPage === true) === fullPage && workspace.alias === alias
    && context.authorizedWorkspaces?.includes(alias) && context.principal === principal
    && installedActionTransport(principal) === role && (String(context.taskId || '').trim() || null) === work
    && (!args.work_id || String(args.work_id).trim() === work);
  guard(matches() && typeof lease?.verify === 'function' && typeof lease.capture === 'function');
  const clearRevision = epoch();
  guard(!work || (Number.isSafeInteger(clearRevision) && clearRevision >= 0));
  const request = Object.freeze({action:'screenshot',workspace:alias,work_id:work,clearRevision,fullPage});
  const verify = () => {
    context.signal?.throwIfAborted();
    guard(matches() && clearRevision === epoch());
    lease.verify();
  };
  verify();

  let pending, captured, measured, failure, driverFailed = false;
  const dimension = n => Number.isSafeInteger(n) && n > 0 && n <= 0xffffffff;
  const host = {
    async exchange(message,signal) {
      const {fullPage} = message;
      guard(!pending && Object.keys(message).length === 2 && message.ordinal === 0
        && fullPage === request.fullPage);
      pending = Promise.resolve().then(async () => {
        signal.throwIfAborted();
        verify();
        try { captured = await lease.capture(fullPage,signal); }
        catch (error) { driverFailed = true; failure = error; throw error; }
      });
      await pending;
      signal.throwIfAborted();
      verify();
      const image = captured?.image, viewport = captured?.viewport;
      guard(typeof captured?.url === 'string' && typeof captured.title === 'string'
        && image?.mimeType === 'image/png' && typeof image.data === 'string'
        && image.fullPage === fullPage && Number.isSafeInteger(image.bytes)
        && image.bytes >= 24 && image.bytes <= MAX_SCREENSHOT_BYTES
        && image.data.length === 4 * Math.ceil(image.bytes / 3)
        && [image.width,image.height,viewport?.width,viewport?.height].every(dimension));
      const png = Buffer.from(image.data,'base64');
      guard(png.length === image.bytes && png.subarray(0,16).equals(PNG_HEADER)
        && png.toString('base64') === image.data
        && png.readUInt32BE(16) === image.width && png.readUInt32BE(20) === image.height);
      // Retain exactly the checked PNG, not a mutable driver object across
      // the child acknowledgment, close and publication checks.
      captured = {url:captured.url,title:captured.title,frames:captured.frames,data:image.data};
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
      return {...body,url:captured.url,title:captured.title,...(captured.frames ? {frames:captured.frames} : {}),
        image:{...image,data:captured.data}};
    }
  };
  try { return await invokeInstalledBrowserScreenshot(config,request,context,host); }
  catch (error) {
    await host.drain();
    if (driverFailed) throw failure;
    throw error;
  }
}
