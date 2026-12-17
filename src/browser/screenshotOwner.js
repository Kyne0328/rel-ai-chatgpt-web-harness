// Stock registration. Normal installed Linux packages replace this file,
// not the shared authenticated Browser Runtime or Playwright driver.
export function browserScreenshot(_workspace,_config,args,_context,lease) {
  return lease.awaitCapture(lease.capture(args.fullPage === true,lease.signal));
}
