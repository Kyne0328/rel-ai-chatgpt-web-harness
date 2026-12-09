; Branch-only native x64 payload. No elevation, signing, network, updater, or
; production installer registration. Never recursively delete anything. The
; resource subtree is removed only after its exact install-root handle has
; been pinned by the uninstaller.
Unicode true
RequestExecutionLevel user
!include "LogicLib.nsh"
!include "WordFunc.nsh"
!ifndef RESOURCE_CLEANUP
  !error "RESOURCE_CLEANUP must name the generated explicit resource cleanup include"
!endif

!define APP_NAME "Rel.AI MCP Native Cutover"
!define APP_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\RelAIMcpNativeCutover"
!define WEBVIEW_KEY "Software\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"
Name "${APP_NAME}"
OutFile "${CANDIDATE_EXE}"
Icon "${PAYLOAD_DIR}\favicon.ico"
UninstallIcon "${PAYLOAD_DIR}\favicon.ico"
InstallDir "$LOCALAPPDATA\${APP_NAME}"
SetCompressor /SOLID lzma

VIProductVersion "${APP_VERSION}.0"
VIAddVersionKey "ProductName" "${APP_NAME}"
VIAddVersionKey "CompanyName" "Rel.AI"
VIAddVersionKey "LegalCopyright" "Copyright 2026 Kyne"
VIAddVersionKey "FileDescription" "Rel.AI MCP native development installer (x64)"
VIAddVersionKey "FileVersion" "${APP_VERSION}.0"

Page instfiles
UninstPage instfiles

Function .onInit
  SetShellVarContext current
  StrCmp "$INSTDIR" "$LOCALAPPDATA\${APP_NAME}" +3
  SetErrorLevel 7
  Abort "The isolated install directory cannot be overridden."

  StrCmp "$PROGRAMFILES64" "$PROGRAMFILES32" 0 +3
  SetErrorLevel 8
  Abort "This development installer requires 64-bit Windows."
  ; The per-machine registration uses the 32-bit view. The documented
  ; per-user registration is shared with the normal HKCU software view.
  SetRegView 32
  ReadRegStr $0 HKLM "${WEBVIEW_KEY}" "pv"
  StrCmp $0 "" check_user
  ${VersionCompare} "$0" "0.0.0.0" $1
  StrCmp $1 1 webview_ready
  check_user:
  ReadRegStr $0 HKCU "${WEBVIEW_KEY}" "pv"
  StrCmp $0 "" webview_missing
  ${VersionCompare} "$0" "0.0.0.0" $1
  StrCmp $1 1 webview_ready
  webview_missing:
  SetErrorLevel 9
  Abort "Install the Microsoft Evergreen WebView2 Runtime from Microsoft first. This installer does not download or bundle it."

  webview_ready:
  SetRegView 64
  System::Call 'kernel32::GetFileAttributesW(w "$INSTDIR") i .r0'
  ${If} $0 != -1
    Goto already_present
  ${EndIf}
  IfFileExists "$SMPROGRAMS\${APP_NAME}.lnk" already_present
  ReadRegStr $0 HKCU "${APP_KEY}" "InstallLocation"
  StrCmp $0 "" done
  already_present:
  SetErrorLevel 10
  Abort "A previous native development candidate must be removed first."
  done:
FunctionEnd

Section "Native dashboard"
  SetOutPath "$INSTDIR"
  File "${PAYLOAD_DIR}\relai-desktop.exe"
  File "${PAYLOAD_DIR}\LICENSE"
  File "${PAYLOAD_DIR}\NOTICE"
  File "${PAYLOAD_DIR}\geist-LICENSE.txt"
  File "${PAYLOAD_DIR}\geist-mono-LICENSE.txt"
  SetOutPath "$INSTDIR\mcp"
  File "${PAYLOAD_DIR}\mcp\relai-mcp.exe"
  SetOutPath "$INSTDIR\resources"
  File /r "${PAYLOAD_DIR}\resources\*"
  SetOutPath "$INSTDIR"
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  CreateShortcut "$SMPROGRAMS\${APP_NAME}.lnk" "$INSTDIR\relai-desktop.exe"
  WriteRegStr HKCU "${APP_KEY}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKCU "${APP_KEY}" "DisplayVersion" "${APP_VERSION}"
  WriteRegStr HKCU "${APP_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${APP_KEY}" "UninstallString" '$\"$INSTDIR\Uninstall.exe$\"'
  WriteRegDWORD HKCU "${APP_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${APP_KEY}" "NoRepair" 1
SectionEnd

; Hold the actual directories open without delete sharing until their
; owned files have been deleted. Open the last component without traversing
; a reparse point, inspect that same handle, and reject redirected ancestors.
!macro PinUninstallDirectory PATH HANDLE
  System::Call 'kernel32::CreateFileW(w "${PATH}",i 0x80,i 3,p 0,i 3,i 0x02200000,p 0) p .r0'
  System::Call '*(i 0,i 0) p .r1'
  System::Call 'kernel32::GetFileInformationByHandleEx(p r0,i 9,p r1,i 8) i .r2'
  System::Call '*$1(i .r3,i)'
  System::Free $1
  IntOp $3 $3 & 0x410
  ${If} $2 = 0
  ${OrIf} $3 <> 0x10
    SetErrorLevel 7
    Abort "The candidate contains a missing or redirected directory."
  ${EndIf}
  System::Call 'kernel32::GetFinalPathNameByHandleW(p r0,w .r4,i ${NSIS_MAX_STRLEN},i 0) i .r5'
  StrCpy $6 "\\?\${PATH}"
  ${If} $5 = 0
  ${OrIf} $5 >= ${NSIS_MAX_STRLEN}
  ${OrIf} $4 != $6
    SetErrorLevel 7
    Abort "The candidate's directory resolves outside its expected path."
  ${EndIf}
  StrCpy ${HANDLE} $0
!macroend

; The verifier-generated include validates every staged directory before
; deleting only receipt-owned files and removing directories bottom-up.
!include "${RESOURCE_CLEANUP}"

Function un.onInit
  SetShellVarContext current
  SetRegView 64
  StrCmp "$INSTDIR" "$LOCALAPPDATA\${APP_NAME}" +3
  SetErrorLevel 7
  Abort "The isolated uninstall directory cannot be overridden."
  ReadRegStr $0 HKCU "${APP_KEY}" "InstallLocation"
  StrCmp "$0" "$INSTDIR" +3
  SetErrorLevel 7
  Abort "This is not the registered development installation."

  !insertmacro PinUninstallDirectory "$INSTDIR" "$R8"
  !insertmacro PinUninstallDirectory "$INSTDIR\mcp" "$R9"
FunctionEnd

Section "Uninstall"
  ; Validate and remove the receipt-owned resources first. Its generated
  ; macro pins the complete directory chain before any file deletion.
  !insertmacro RemoveNativeResources
  Delete "$SMPROGRAMS\${APP_NAME}.lnk"
  Delete "$INSTDIR\relai-desktop.exe"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\NOTICE"
  Delete "$INSTDIR\geist-LICENSE.txt"
  Delete "$INSTDIR\geist-mono-LICENSE.txt"
  Delete "$INSTDIR\mcp\relai-mcp.exe"
  System::Call 'kernel32::CloseHandle(p $R9)'
  RMDir "$INSTDIR\mcp"
  Delete "$INSTDIR\Uninstall.exe"
  System::Call 'kernel32::CloseHandle(p $R8)'
  RMDir "$INSTDIR"
  DeleteRegKey HKCU "${APP_KEY}"
SectionEnd
