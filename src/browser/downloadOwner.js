// Stock-only action. Installed Linux replaces the registration in full.
export async function browserDownload(_workspace,_config,_args,_context,lease) {
  const result = await lease.stage();
  lease.publish();
  return {ok:true,path:lease.path,...result,changed:true};
}
