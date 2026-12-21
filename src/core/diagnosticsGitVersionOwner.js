// Unselected source and platforms retain their existing configured Git version
// check. The normal Debian release replaces this owner, not the caller.
export async function diagnosticsGitVersion(git, observeConfiguredGit, desktopProbe) {
  const systemVersion = desktopProbe ? await desktopProbe(git) : null;
  return systemVersion ?? observeConfiguredGit();
}
