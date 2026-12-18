; Riddle RAR installer hooks (included by Tauri's NSIS template).
; The app writes its Explorer right-click menu under HKCU itself; the
; uninstaller removes it so nothing is left behind. Keep the extension list
; in sync with ARCHIVE_EXTS in src-tauri/src/shell.rs.

!macro NSIS_HOOK_PREUNINSTALL
  DeleteRegKey HKCU "Software\Classes\*\shell\RiddleRAR"
  DeleteRegKey HKCU "Software\Classes\Directory\shell\RiddleRAR"
  DeleteRegKey HKCU "Software\Classes\SystemFileAssociations\.7z\shell\RiddleRAR.Extract"
  DeleteRegKey HKCU "Software\Classes\SystemFileAssociations\.zip\shell\RiddleRAR.Extract"
  DeleteRegKey HKCU "Software\Classes\SystemFileAssociations\.rar\shell\RiddleRAR.Extract"
  DeleteRegKey HKCU "Software\Classes\SystemFileAssociations\.tar\shell\RiddleRAR.Extract"
  DeleteRegKey HKCU "Software\Classes\SystemFileAssociations\.gz\shell\RiddleRAR.Extract"
  DeleteRegKey HKCU "Software\Classes\SystemFileAssociations\.tgz\shell\RiddleRAR.Extract"
  DeleteRegKey HKCU "Software\Classes\SystemFileAssociations\.xz\shell\RiddleRAR.Extract"
  DeleteRegKey HKCU "Software\Classes\SystemFileAssociations\.txz\shell\RiddleRAR.Extract"
  DeleteRegKey HKCU "Software\Classes\SystemFileAssociations\.bz2\shell\RiddleRAR.Extract"
  DeleteRegKey HKCU "Software\Classes\SystemFileAssociations\.tbz2\shell\RiddleRAR.Extract"
  DeleteRegKey HKCU "Software\Classes\SystemFileAssociations\.zst\shell\RiddleRAR.Extract"
  DeleteRegKey HKCU "Software\Classes\SystemFileAssociations\.tzst\shell\RiddleRAR.Extract"
  DeleteRegKey HKCU "Software\Classes\SystemFileAssociations\.iso\shell\RiddleRAR.Extract"
  DeleteRegKey HKCU "Software\Classes\SystemFileAssociations\.cab\shell\RiddleRAR.Extract"
  DeleteRegKey HKCU "Software\Classes\SystemFileAssociations\.wim\shell\RiddleRAR.Extract"
  DeleteRegKey HKCU "Software\Classes\SystemFileAssociations\.arj\shell\RiddleRAR.Extract"
  DeleteRegKey HKCU "Software\Classes\SystemFileAssociations\.lzh\shell\RiddleRAR.Extract"
  DeleteRegKey HKCU "Software\Classes\SystemFileAssociations\.001\shell\RiddleRAR.Extract"
!macroend

; Version 2.2 renamed the app from "Riddle-RAR" to "Riddle RAR". Windows keeps
; installs apart by that name, so an update would otherwise leave the old copy,
; its shortcuts and its Apps list entry behind. Remove them once the new copy is
; in place. Settings and saved passwords are kept: they live under the app id,
; which did not change.
!macro NSIS_HOOK_POSTINSTALL
  Push $0
  Push $1
  ReadRegStr $0 HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Riddle-RAR" "InstallLocation"
  ${If} $0 != ""
    ; Tauri stores the folder in quotes.
    StrCpy $1 $0 1
    ${If} $1 == '"'
      StrCpy $0 $0 "" 1
      StrCpy $0 $0 -1
    ${EndIf}
    ${If} $0 != $INSTDIR
    ${AndIf} ${FileExists} "$0\riddle-rar.exe"
      ; The updater closes the old app just before this runs.
      Sleep 1500
      Delete /REBOOTOK "$0\riddle-rar.exe"
      Delete /REBOOTOK "$0\uninstall.exe"
      RMDir /r /REBOOTOK "$0\bin"
      RMDir /REBOOTOK "$0"
    ${EndIf}
    DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Riddle-RAR"
    DeleteRegKey HKCU "Software\Riddle Coding\Riddle-RAR"
  ${EndIf}
  ${If} ${FileExists} "$DESKTOP\Riddle-RAR.lnk"
    Delete "$DESKTOP\Riddle-RAR.lnk"
    ${IfNot} ${FileExists} "$DESKTOP\${PRODUCTNAME}.lnk"
      CreateShortcut "$DESKTOP\${PRODUCTNAME}.lnk" "$INSTDIR\${MAINBINARYNAME}.exe"
    ${EndIf}
  ${EndIf}
  Delete "$SMPROGRAMS\Riddle-RAR.lnk"
  Pop $1
  Pop $0
!macroend
