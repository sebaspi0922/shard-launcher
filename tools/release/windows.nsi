Unicode true
Name "Shard"
OutFile "${ROOT}\dist\Shard-${VERSION}-windows-x86_64-setup.exe"
InstallDir "$LOCALAPPDATA\Programs\Shard"
; The folder of the installed copy, if there is one: updating replaces it there.
InstallDirRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Shard" "UninstallString"
RequestExecutionLevel user

Page directory
Page instfiles
UninstPage uninstConfirm
UninstPage instfiles

Section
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
