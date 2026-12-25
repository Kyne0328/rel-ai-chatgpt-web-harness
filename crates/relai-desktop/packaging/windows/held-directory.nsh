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
