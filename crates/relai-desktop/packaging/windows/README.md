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
browser binaries are in this installer. The branch candidate includes the
locked native `mcp/relai-mcp.exe` payload under its own install directory.
It does not add that executable to PATH, register it as an app or MCP
default, or enable it when the dashboard starts.

Archive verification and installed-payload byte checks verify both executables
at their exact paths. The hosted job also invokes the installed MCP file by
absolute path with a disposable configuration: metadata-only discovery works,
no grant and ungranted files are refused, and a scoped read returns the exact
line from the configured root instead of the process working directory. No
extra Windows MCP actions are enabled. This is separate from the installed UI
check. The NSIS archive contains the pinned compiler's temporary guard DLL,
which is checked against the compiler input and is not an installed file. Only a fresh hosted Windows runner may
install the candidate. The job checks the Start menu target and uses a
synthetic owner-controlled configuration and isolated WebView2 profile.
Windows UI Automation must observe a healthy dashboard with one configured
project. The app must close normally via Windows and uninstallation must
refuse a synthetic redirected MCP directory, then remove only the normal
test package's files and registration. A visible launch
and normal exit are not inferred from executable or installer creation.

This workflow does not upload any installer. Release signing, upgrade
compatibility, production registration, and full third-party notices are
outside this branch-only packaging check.
