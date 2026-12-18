; Native x64 payload. Release-input mode uses the historical default per-user
; identity. Only the migration build accepts an exact, verified stock install.
; No mode elevates,
; signs, contacts the network, or changes updater state. Never recursively
; delete anything. The uninstaller pins each exact directory before cleanup.
Unicode true
RequestExecutionLevel user
!include "LogicLib.nsh"
!include "WordFunc.nsh"
!ifndef RESOURCE_CLEANUP
  !error "RESOURCE_CLEANUP must name the generated explicit resource cleanup include"
!endif

!ifdef RELAI_RELEASE_INPUT
  !define APP_NAME "Rel.AI MCP"
  !define APP_EXE "Rel.AI MCP.exe"
  !define UNINSTALL_EXE "Uninstall Rel.AI MCP.exe"
  ; Compatibility identity of the historical com.relai.mcp installer.
  !define INSTALL_ID "ec2789f2-8b77-5e50-ae3c-6c12a7aa6ecb"
  !define INSTALL_KEY "Software\${INSTALL_ID}"
  !define APP_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${INSTALL_ID}"
  !define APP_HOME "$LOCALAPPDATA\Programs\${APP_NAME}"
  !define INSTALLER_DESCRIPTION "Rel.AI MCP native per-user installer (x64)"
!else
  !define APP_NAME "Rel.AI MCP Native Cutover"
  !define APP_EXE "relai-desktop.exe"
  !define UNINSTALL_EXE "Uninstall.exe"
  !define APP_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\RelAIMcpNativeCutover"
  !define APP_HOME "$LOCALAPPDATA\${APP_NAME}"
  !define INSTALLER_DESCRIPTION "Rel.AI MCP native development installer (x64)"
!endif
!define WEBVIEW_KEY "Software\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"
!ifdef RELAI_MIGRATION_HELPER
  !ifndef RELAI_RELEASE_INPUT
    !error "The Windows migration helper is restricted to stock-identity packaging."
  !endif
  !include "FileFunc.nsh"
  Var MigrationMode
  Var MigrationStockReceipt
  Var MigrationHandoff
!endif
!ifdef RELAI_MIGRATION_CURRENT_INVENTORY
  !ifndef RELAI_MIGRATION_HELPER
    !error "A current stock receipt requires the migration helper."
  !endif
!endif
!ifdef RELAI_NATIVE_PREDECESSOR_FIXTURE
  !ifndef RELAI_MIGRATION_HELPER
    !error "The pinned predecessor fixture requires the migration helper."
  !endif
  !if "${APP_VERSION}" != "1.4.0"
    !error "The pinned predecessor fixture only tests a 1.4.0 successor."
  !endif
!endif
Name "${APP_NAME}"
OutFile "${CANDIDATE_EXE}"
Icon "${PAYLOAD_DIR}\favicon.ico"
UninstallIcon "${PAYLOAD_DIR}\favicon.ico"
InstallDir "${APP_HOME}"
SetCompressor /SOLID lzma

VIProductVersion "${APP_VERSION}.0"
VIAddVersionKey "ProductName" "${APP_NAME}"
VIAddVersionKey "CompanyName" "Rel.AI"
VIAddVersionKey "LegalCopyright" "Copyright 2026 Kyne"
VIAddVersionKey "FileDescription" "${INSTALLER_DESCRIPTION}"
VIAddVersionKey "FileVersion" "${APP_VERSION}.0"

Page instfiles
!ifndef RELAI_MIGRATION_HELPER
  UninstPage instfiles
!endif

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
    Abort "The native package path contains a missing or redirected directory."
  ${EndIf}
  System::Call 'kernel32::GetFinalPathNameByHandleW(p r0,w .r4,i ${NSIS_MAX_STRLEN},i 0) i .r5'
  StrCpy $6 "\\?\${PATH}"
  ${If} $5 = 0
  ${OrIf} $5 >= ${NSIS_MAX_STRLEN}
  ${OrIf} $4 != $6
    SetErrorLevel 7
    Abort "The native package directory resolves outside its expected path."
  ${EndIf}
  StrCpy ${HANDLE} $0
!macroend

Function .onInit
  !ifdef RELAI_UNINSTALLER_OUTPUT
    Return
  !endif
  !ifdef RELAI_MIGRATION_HELPER
    StrCpy $MigrationMode "0"
    StrCpy $MigrationHandoff ""
    ; electron-updater 6.8.11 NsisUpdater for quitAndInstall(true, true).
    ${GetParameters} $0
    StrCmpS "$0" "--updated /S --force-run" 0 +2
    StrCpy $MigrationHandoff " --force-run"
  !endif
  SetShellVarContext current
  StrCmp "$INSTDIR" "${APP_HOME}" +3
  SetErrorLevel 7
  Abort "The isolated install directory cannot be overridden."

  StrCmp "$PROGRAMFILES64" "$PROGRAMFILES32" 0 +3
  SetErrorLevel 8
  Abort "This installer requires 64-bit Windows."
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
  !ifdef RELAI_RELEASE_INPUT
    ; A custom-path or machine-wide stock installation must not become a
    ; second install. This build input does not run the legacy uninstaller.
    SetRegView 32
    ReadRegStr $0 HKLM "${INSTALL_KEY}" "InstallLocation"
    StrCmp $0 "" +2
    Goto already_present
    ReadRegStr $0 HKLM "${APP_KEY}" "UninstallString"
    StrCmp $0 "" +2
    Goto already_present
    SetRegView 64
    ReadRegStr $0 HKLM "${INSTALL_KEY}" "InstallLocation"
    StrCmp $0 "" +2
    Goto already_present
    ReadRegStr $0 HKLM "${APP_KEY}" "UninstallString"
    StrCmp $0 "" +2
    Goto already_present
    !ifdef RELAI_MIGRATION_HELPER
      ; This is a branch hint only. The helper authenticates every stock file
      ; and the complete known registration before any directory activation.
      ReadRegStr $0 HKCU "${APP_KEY}" "DisplayVersion"
      ${If} $0 == "1.2.0"
        StrCpy $MigrationMode "1"
        Goto done
      ${EndIf}
      !ifdef RELAI_MIGRATION_CURRENT_INVENTORY
        ${If} $0 == "1.3.0"
          ${VersionCompare} "${APP_VERSION}" "1.3.0" $1
          StrCmp $1 1 +2
          Goto already_present
          StrCpy $MigrationMode "2"
          Goto done
        ${EndIf}
      !endif
      !ifdef RELAI_NATIVE_PREDECESSOR_FIXTURE
        ${If} $0 == "1.3.65535"
          ${If} $MigrationHandoff == ""
            Goto already_present
          ${EndIf}
          StrCpy $MigrationMode "3"
          Goto done
        ${EndIf}
      !endif
      ; An updater launch must not fall through to a new install.
      ${If} $MigrationHandoff != ""
        Goto already_present
      ${EndIf}
    !endif
    ReadRegStr $0 HKCU "${INSTALL_KEY}" "InstallLocation"
    StrCmp $0 "" +2
    Goto already_present
    ReadRegStr $0 HKCU "${APP_KEY}" "UninstallString"
    StrCmp $0 "" +2
    Goto already_present
    IfFileExists "$DESKTOP\${APP_NAME}.lnk" already_present
  !endif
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
  Abort "An existing Rel.AI MCP installation or shortcut must not be replaced by this installer."
  done:
  !ifdef RELAI_RELEASE_INPUT
    ; The new path is fixed under the per-user Programs directory. Hold
    ; that actual non-redirected directory open through payload creation.
    CreateDirectory "$LOCALAPPDATA\Programs"
    !insertmacro PinUninstallDirectory "$LOCALAPPDATA\Programs" "$R7"
  !endif
FunctionEnd

Section "Native dashboard"
!ifdef RELAI_UNINSTALLER_OUTPUT
  WriteUninstaller "${RELAI_UNINSTALLER_OUTPUT}"
!else
  !ifdef RELAI_MIGRATION_HELPER
    ${If} $MigrationMode != "0"
      InitPluginsDir
      SetOutPath "$PLUGINSDIR"
      File "/oname=relai-windows-migration.exe" "${RELAI_MIGRATION_HELPER_BINARY}"
      ${If} $MigrationMode == "1"
        File "/oname=relai-stock-inventory.json" "${RELAI_MIGRATION_INVENTORY}"
        StrCpy $MigrationStockReceipt "$PLUGINSDIR\relai-stock-inventory.json"
      !ifdef RELAI_MIGRATION_CURRENT_INVENTORY
      ${ElseIf} $MigrationMode == "2"
        File "/oname=relai-stock-current-inventory.json" "${RELAI_MIGRATION_CURRENT_INVENTORY}"
        StrCpy $MigrationStockReceipt "$PLUGINSDIR\relai-stock-current-inventory.json"
      !endif
      !ifdef RELAI_NATIVE_PREDECESSOR_FIXTURE
      ${ElseIf} $MigrationMode == "3"
        File "/oname=relai-native-predecessor-fixture.json" "${RELAI_NATIVE_PREDECESSOR_FIXTURE}"
        StrCpy $MigrationStockReceipt "$PLUGINSDIR\relai-native-predecessor-fixture.json"
      !endif
      ${EndIf}
      File "/oname=relai-native-inventory.json" "${RELAI_NATIVE_INVENTORY}"
      ClearErrors
      !ifdef RELAI_NATIVE_PREDECESSOR_FIXTURE
      ${If} $MigrationMode == "3"
        ExecWait '"$PLUGINSDIR\relai-windows-migration.exe" reserve-native-fixture-stage "$MigrationStockReceipt" "${APP_VERSION}"$MigrationHandoff' $0
      ${Else}
      !endif
        ExecWait '"$PLUGINSDIR\relai-windows-migration.exe" reserve-stage "$MigrationStockReceipt" "${APP_VERSION}"$MigrationHandoff' $0
      !ifdef RELAI_NATIVE_PREDECESSOR_FIXTURE
      ${EndIf}
      !endif
      ${If} ${Errors}
      ${OrIf} $0 != 0
        SetErrorLevel 11
        Abort "The original installation is not eligible for native replacement, or an existing staging directory was retained."
      ${EndIf}
      StrCpy $INSTDIR "$LOCALAPPDATA\Programs\Rel.AI MCP.native-stage"
      ; Keep the verified stage root open without delete-sharing while NSIS
      ; writes payload files. The helper reopens and validates it after close.
      !insertmacro PinUninstallDirectory "$INSTDIR" "$R6"
    ${EndIf}
  !endif
  SetOutPath "$INSTDIR"
  File "${PAYLOAD_DIR}\${APP_EXE}"
  File "${PAYLOAD_DIR}\LICENSE"
  File "${PAYLOAD_DIR}\NOTICE"
  File "${PAYLOAD_DIR}\geist-LICENSE.txt"
  File "${PAYLOAD_DIR}\geist-mono-LICENSE.txt"
  SetOutPath "$INSTDIR\mcp"
  File "${PAYLOAD_DIR}\mcp\relai-mcp.exe"
  SetOutPath "$INSTDIR\resources"
  File /r "${PAYLOAD_DIR}\resources\*"
  SetOutPath "$INSTDIR"
  !ifdef RELAI_MIGRATION_HELPER
    File "/oname=${UNINSTALL_EXE}" "${RELAI_MIGRATION_UNINSTALLER}"
    ${If} $MigrationMode != "0"
      ; Release both the working directory and held stage root immediately
      ; before the helper pins and verifies the exact staged tree.
      SetOutPath "$PLUGINSDIR"
      System::Call 'kernel32::CloseHandle(p $R6) i .r0'
      ${If} $0 = 0
        SetErrorLevel 12
        Abort "The verified native stage could not be released for activation."
      ${EndIf}
      ClearErrors
      !ifdef RELAI_NATIVE_PREDECESSOR_FIXTURE
      ${If} $MigrationMode == "3"
        ExecWait '"$PLUGINSDIR\relai-windows-migration.exe" publish-native-fixture "$MigrationStockReceipt" "$PLUGINSDIR\relai-native-inventory.json" "${RELAI_NATIVE_INVENTORY_SHA256}" "${APP_VERSION}"$MigrationHandoff' $0
      ${Else}
      !endif
        ExecWait '"$PLUGINSDIR\relai-windows-migration.exe" publish-installed "$MigrationStockReceipt" "$PLUGINSDIR\relai-native-inventory.json" "${RELAI_NATIVE_INVENTORY_SHA256}" "${APP_VERSION}"$MigrationHandoff' $0
      !ifdef RELAI_NATIVE_PREDECESSOR_FIXTURE
      ${EndIf}
      !endif
      ${If} ${Errors}
        SetErrorLevel 12
        Abort "The native activation helper could not run."
      ${ElseIf} $0 == 4
        SetErrorLevel 13
        !ifdef RELAI_NATIVE_PREDECESSOR_FIXTURE
        ${If} $MigrationMode == "3"
          Abort "The native successor was installed, but prior files may remain at Rel.AI MCP.native-backup."
        ${EndIf}
        !endif
        Abort "The native app was installed, but old Electron files may remain at Rel.AI MCP.electron-backup."
      ${ElseIf} $0 == 5
        SetErrorLevel 14
        Abort "The native app was installed, but could not reopen automatically. Open Rel.AI MCP from the Start menu."
      ${ElseIf} $0 != 0
        SetErrorLevel 12
        Abort "Windows native activation did not complete. The original files were not deleted."
      ${EndIf}
      StrCpy $INSTDIR "${APP_HOME}"
      !ifdef RELAI_NATIVE_PREDECESSOR_FIXTURE
      ${If} $MigrationMode == "3"
        DetailPrint "Native successor activated and verified prior native files removed."
      ${Else}
      !endif
        DetailPrint "Native installation activated and verified stock Electron files removed."
      !ifdef RELAI_NATIVE_PREDECESSOR_FIXTURE
      ${EndIf}
      !endif
      Goto migration_done
    ${EndIf}
  !else
    WriteUninstaller "$INSTDIR\${UNINSTALL_EXE}"
  !endif
  CreateShortcut "$SMPROGRAMS\${APP_NAME}.lnk" "$INSTDIR\${APP_EXE}"
  !ifdef RELAI_RELEASE_INPUT
    CreateShortcut "$DESKTOP\${APP_NAME}.lnk" "$INSTDIR\${APP_EXE}"
    WriteRegStr HKCU "${INSTALL_KEY}" "InstallLocation" "$INSTDIR"
    WriteRegStr HKCU "${INSTALL_KEY}" "ShortcutName" "${APP_NAME}"
    WriteRegStr HKCU "${APP_KEY}" "DisplayIcon" "$INSTDIR\${APP_EXE},0"
  !endif
  WriteRegStr HKCU "${APP_KEY}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKCU "${APP_KEY}" "DisplayVersion" "${APP_VERSION}"
  WriteRegStr HKCU "${APP_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${APP_KEY}" "UninstallString" '$\"$INSTDIR\${UNINSTALL_EXE}$\"'
  WriteRegDWORD HKCU "${APP_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${APP_KEY}" "NoRepair" 1
  !ifdef RELAI_MIGRATION_HELPER
    migration_done:
  !endif
  !ifdef RELAI_RELEASE_INPUT
    System::Call 'kernel32::CloseHandle(p $R7)'
  !endif
!endif
SectionEnd

!ifndef RELAI_MIGRATION_HELPER
; The verifier-generated include validates every staged directory before
; deleting only receipt-owned files and removing directories bottom-up.
!include "${RESOURCE_CLEANUP}"

Function un.onInit
  SetShellVarContext current
  SetRegView 64
  StrCmp "$INSTDIR" "${APP_HOME}" +3
  SetErrorLevel 7
  Abort "The isolated uninstall directory cannot be overridden."
  ReadRegStr $0 HKCU "${APP_KEY}" "InstallLocation"
  StrCmp "$0" "$INSTDIR" +3
  SetErrorLevel 7
  Abort "This is not the registered native installation."

  !insertmacro PinUninstallDirectory "$INSTDIR" "$R8"
  !insertmacro PinUninstallDirectory "$INSTDIR\mcp" "$R9"
FunctionEnd

Section "Uninstall"
  ; Validate and remove the receipt-owned resources first. Its generated
  ; macro pins the complete directory chain before any file deletion.
  !insertmacro RemoveNativeResources
  Delete "$SMPROGRAMS\${APP_NAME}.lnk"
  !ifdef RELAI_RELEASE_INPUT
    Delete "$DESKTOP\${APP_NAME}.lnk"
  !endif
  Delete "$INSTDIR\${APP_EXE}"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\NOTICE"
  Delete "$INSTDIR\geist-LICENSE.txt"
  Delete "$INSTDIR\geist-mono-LICENSE.txt"
  Delete "$INSTDIR\mcp\relai-mcp.exe"
  System::Call 'kernel32::CloseHandle(p $R9)'
  RMDir "$INSTDIR\mcp"
  Delete "$INSTDIR\${UNINSTALL_EXE}"
  System::Call 'kernel32::CloseHandle(p $R8)'
  RMDir "$INSTDIR"
  DeleteRegKey HKCU "${APP_KEY}"
  !ifdef RELAI_RELEASE_INPUT
    DeleteRegKey HKCU "${INSTALL_KEY}"
  !endif
SectionEnd

!endif
