# Native Windows installer candidate

On the rust-port branch, the Windows installer job builds the normal x64
Rust executable with the real React dashboard embedded, then makes an
unsigned, per-user NSIS test installer. Its install directory, Start menu
shortcut and Windows uninstall registration use the distinct "Rel.AI MCP
Native Cutover" identity. The executable retains the application's
com.relai.mcp identifier. The existing Electron installer, updater,
signing, production install and release jobs do not use this recipe.

The installer requires a preinstalled Microsoft Evergreen WebView2 Runtime
and checks Microsoft's documented registration. It does not bundle a
runtime, use Edge preview channels in the gate, download a bootstrapper,
run anything after installation or install as administrator. Windows or
the administrator services the system WebView. No Node.js, Electron, or
browser binaries are in this installer.

Archive verification and installed-payload byte checks are separate from
running the real installed app. Only a fresh hosted Windows runner may
install the candidate. The job checks the Start menu target and uses a
synthetic owner-controlled configuration and isolated WebView2 profile.
Windows UI Automation must observe a healthy dashboard with one configured
project. The app must close normally via Windows and uninstallation must
remove only the test package's files and registration. A visible launch
and normal exit are not inferred from executable or installer creation.

This workflow does not upload any installer. Release signing, upgrade
compatibility, production registration, and full third-party notices are
outside this branch-only packaging check.
