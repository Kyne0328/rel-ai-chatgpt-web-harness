; Standalone, per-launch native dashboard. Never choose the extraction path
; from argv, the outer filename, a previous install or an inherited TEMP.
Unicode true
RequestExecutionLevel user
SilentInstall silent
AutoCloseWindow true
CRCCheck force
!include "LogicLib.nsh"
!include "FileFunc.nsh"
!include "WordFunc.nsh"
!include "held-directory.nsh"
!include "${RESOURCE_CLEANUP}"
!define APP_EXE "Rel.AI MCP.exe"
!define OWNER_EXE "relai-portable-owner.exe"
!define WEBVIEW_KEY "Software\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"
Name "Rel.AI MCP"
OutFile "${PORTABLE_EXE}"
Icon "${PAYLOAD_DIR}\favicon.ico"
SetCompressor /SOLID lzma
VIProductVersion "${APP_VERSION}.0"
VIAddVersionKey "ProductName" "Rel.AI MCP"
VIAddVersionKey "CompanyName" "Rel.AI"
VIAddVersionKey "LegalCopyright" "Copyright 2026 Kyne"
VIAddVersionKey "FileDescription" "Rel.AI MCP native portable desktop (x64)"
VIAddVersionKey "FileVersion" "${APP_VERSION}.0"

Function .onInit
  SetErrorLevel 78
  SetShellVarContext current
  StrCmp "$PROGRAMFILES64" "$PROGRAMFILES32" unavailable
  SetRegView 32
  ReadRegStr $0 HKLM "${WEBVIEW_KEY}" "pv"
  StrCmp $0 "" 0 compare_version
  ReadRegStr $0 HKCU "${WEBVIEW_KEY}" "pv"
  StrCmp $0 "" unavailable
  compare_version:
  ${VersionCompare} "$0" "0.0.0.0" $1
  StrCmp $1 1 0 unavailable
  System::Call 'kernel32::GetCommandLineW() p .r0'
  System::Call 'kernel32::lstrlenW(p r0) i .r1'
  IntCmp $1 ${NSIS_MAX_STRLEN} unavailable 0 unavailable
  ${GetParameters} $R4
  StrCmp $R4 "" 0 unavailable
  Return
  unavailable:
    Abort
FunctionEnd

; Create a fresh non-inheriting DACL for the actual token user. Never reuse
; an existing directory, even one whose name happens to be a valid GUID.
Function ReservePortableRoot
  !insertmacro PinUninstallDirectory "$LOCALAPPDATA" "$R5"
  System::Call 'ole32::CoCreateGuid(g .r0) i .r1'
  StrCmp $1 0 0 refused
  StrLen $1 $0
  StrCmp $1 38 0 refused
  StrCpy $INSTDIR "$LOCALAPPDATA\RelAI-$0"
  StrLen $1 $LOCALAPPDATA
  IntOp $1 $1 + 45
  StrLen $2 $INSTDIR
  StrCmp $1 $2 0 refused
  StrLen $1 $R4
  IntOp $1 $1 + $2
  IntOp $1 $1 + 32
  IntCmp $1 ${NSIS_MAX_STRLEN} refused 0 refused

  System::Call 'kernel32::GetCurrentProcess() p .r0'
  System::Call 'advapi32::OpenProcessToken(p r0,i 8,*p .r1) i .r2'
  StrCmp $2 0 refused
  System::Alloc 256
  Pop $3
  StrCmp $3 0 refused
  System::Call 'advapi32::GetTokenInformation(p r1,i 1,p r3,i 256,*i .r0) i .r2'
  System::Call 'kernel32::CloseHandle(p r1)'
  StrCmp $2 0 refused
  System::Call '*$3(p .r0)'
  System::Call 'advapi32::ConvertSidToStringSidW(p r0,*p .r1) i .r2'
  System::Free $3
  StrCmp $2 0 refused
  System::Call 'kernel32::lstrcpynW(w .r3,p r1,i 256)'
  System::Call 'kernel32::LocalFree(p r1)'
  StrCmp $3 "" refused
  System::Call 'advapi32::ConvertStringSecurityDescriptorToSecurityDescriptorW(w "O:$3D:P(A;OICI;FA;;;$3)",i 1,*p .r4,p 0) i .r2'
  StrCmp $2 0 refused
  ; NSIS is a 32-bit Unicode process even when packaging the x64 desktop.
  System::Call '*(i 12,p r4,i 0) p .r1'
  StrCmp $1 0 refused
  System::Call 'kernel32::CreateDirectoryW(w "$INSTDIR",p r1) i .r2'
  System::Free $1
  System::Call 'kernel32::LocalFree(p r4)'
  StrCmp $2 0 refused
  !insertmacro PinUninstallDirectory "$INSTDIR" "$R8"
  Return
  refused:
    SetErrorLevel 78
    Abort
FunctionEnd

Section
  Call ReservePortableRoot
  ClearErrors
  SetOutPath "$INSTDIR"
  File "${PAYLOAD_DIR}\${APP_EXE}"
  File /oname=${OWNER_EXE} "${OWNER_BINARY}"
  File "${PAYLOAD_DIR}\LICENSE"
  File "${PAYLOAD_DIR}\NOTICE"
  File "${PAYLOAD_DIR}\geist-LICENSE.txt"
  File "${PAYLOAD_DIR}\geist-mono-LICENSE.txt"
  File "${PAYLOAD_DIR}\favicon.ico"
  SetOutPath "$INSTDIR\mcp"
  File "${PAYLOAD_DIR}\mcp\relai-mcp.exe"
  SetOutPath "$INSTDIR\resources"
  File /r "${PAYLOAD_DIR}\resources\*"
  SetOutPath "$INSTDIR"
  IfErrors failed
  !insertmacro PinUninstallDirectory "$INSTDIR\mcp" "$R9"

  ; The one measured child owns the desktop generations. NSIS does not
  ; infer restart from an exit code, and keeps all pins through ExecWait.
  ClearErrors
  ExecWait '"$INSTDIR\${OWNER_EXE}"' $R6
  IfErrors 0 +2
  StrCpy $R6 78
  ClearErrors
  SetOutPath "$LOCALAPPDATA"
  !insertmacro RemoveNativeResources
  Delete "$INSTDIR\${APP_EXE}"
  Delete "$INSTDIR\${OWNER_EXE}"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\NOTICE"
  Delete "$INSTDIR\geist-LICENSE.txt"
  Delete "$INSTDIR\geist-mono-LICENSE.txt"
  Delete "$INSTDIR\favicon.ico"
  Delete "$INSTDIR\mcp\relai-mcp.exe"
  System::Call 'kernel32::CloseHandle(p $R9)'
  RMDir "$INSTDIR\mcp"
  System::Call 'kernel32::CloseHandle(p $R8)'
  RMDir "$INSTDIR"
  IfErrors failed
  System::Call 'kernel32::CloseHandle(p $R5)'
  SetErrorLevel $R6
  Goto done
  failed:
    ; Do not traverse a changed or in-use directory to force cleanup.
    SetErrorLevel 78
    Abort
  done:
SectionEnd
