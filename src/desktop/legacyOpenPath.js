export async function openDesktopPath(workspace, _config, _args, _context, bridge, select) {
  if (!bridge) throw new Error('Structured desktop operations require the Rel.AI desktop launcher.');
  const selected = select();
  const native = await bridge({action:'open_path',path:selected.absolutePath});
  const platform = String(native?.platform || '').trim();
  return {ok:true,workspace:String(workspace.alias || ''),action:'open_path',
    ...(platform ? {platform} : {}),path:selected.relativePath,kind:selected.kind};
}
