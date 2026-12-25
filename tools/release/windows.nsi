Unicode true
Name "Shard"
OutFile "${ROOT}\dist\Shard-${VERSION}-windows-x86_64-setup.exe"
InstallDir "$LOCALAPPDATA\Programs\Shard"
; The folder of the installed copy, if there is one: updating replaces it there.
InstallDirRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Shard" "UninstallString"
RequestExecutionLevel user
; Windows does not replace a program that is open. Without "Ignore", the installer does not
; go on and register a version that it did not install.
AllowSkipFiles off
!define IN_USE "Can't replace this file:$\r$\n$0$\r$\n$\r$\nIf Shard is open, close it. If it is hidden in the tray, right-click its icon and choose Quit. Also close any AI agent that uses it. If your own server is on, turn it off with: shard host stop <server>. Then click Retry."
FileErrorText "" "${IN_USE}"

Page directory
Page instfiles
UninstPage uninstConfirm
UninstPage instfiles

Section
  ; shard-ui.exe is replaced first: if shard.exe is in use, stop before changing anything.
  ; It can be an own server, which has no window. "a" opens it to write and does not change it.
  StrCpy $0 "$INSTDIR\shard.exe"
  retry:
  IfFileExists "$0" 0 free
  SetFileAttributes "$0" NORMAL
  ClearErrors
  FileOpen $1 "$0" a
  FileClose $1
  IfErrors 0 free
  MessageBox MB_RETRYCANCEL|MB_ICONSTOP "${IN_USE}" /SD IDCANCEL IDRETRY retry
  Abort
  free:
  SetOutPath "$INSTDIR"
  File "${ROOT}\target\release\shard-ui.exe"
  File "${ROOT}\target\release\shard.exe"
  File "${ROOT}\LICENSE"
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  CreateShortcut "$SMPROGRAMS\Shard.lnk" "$INSTDIR\shard-ui.exe"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Shard" "DisplayName" "Shard"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Shard" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Shard" "UninstallString" '"$INSTDIR\Uninstall.exe"'
SectionEnd

Section "Uninstall"
  Delete "$SMPROGRAMS\Shard.lnk"
  Delete "$INSTDIR\shard-ui.exe"
  Delete "$INSTDIR\shard.exe"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Shard"
SectionEnd
