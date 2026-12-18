; Riddle-RAR installer hooks (included by Tauri's NSIS template).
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
