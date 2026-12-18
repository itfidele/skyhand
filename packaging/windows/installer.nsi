; Per-user installer: no administrator rights, nothing outside the user's profile.
; makensis -DVERSION=0.2.0 -DNUMBERS=0.2.0.0 -DFILES=<dir> -DOUTPUT=<exe> installer.nsi
Unicode true
!include "MUI2.nsh"
!define UNINSTALL "Software\Microsoft\Windows\CurrentVersion\Uninstall\com.nexttek.skyhand"

Name "Skyhand"
OutFile "${OUTPUT}"
RequestExecutionLevel user
InstallDir "$LOCALAPPDATA\Programs\Skyhand"
InstallDirRegKey HKCU "Software\Nexttek\Skyhand" "InstallDir"
SetCompressor /SOLID lzma
VIProductVersion "${NUMBERS}"
VIAddVersionKey "ProductName" "Skyhand"
VIAddVersionKey "CompanyName" "Nexttek"
VIAddVersionKey "FileDescription" "Skyhand Setup"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "MIT License"

!define MUI_ICON "skyhand.ico"
!define MUI_UNICON "skyhand.ico"
!define MUI_FINISHPAGE_RUN "$INSTDIR\skyhand-app.exe"
!define MUI_FINISHPAGE_RUN_TEXT "Open Skyhand"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

; The background agent has no window to close. Tasks are saved as they run.
!macro StopSkyhand
  nsExec::Exec 'taskkill.exe /F /IM skyhand-app.exe'
  Pop $0
  nsExec::Exec 'taskkill.exe /F /IM skyhand-daemon.exe'
  Pop $0
  nsExec::Exec 'taskkill.exe /F /IM skyhand.exe'
  Pop $0
  Sleep 500
!macroend

Section "Skyhand"
  !insertmacro StopSkyhand
  SetOutPath "$INSTDIR"
  SetOverwrite on
  File "${FILES}\*.*"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  CreateShortcut "$SMPROGRAMS\Skyhand.lnk" "$INSTDIR\skyhand-app.exe"
  WriteRegStr HKCU "Software\Nexttek\Skyhand" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL}" "DisplayName" "Skyhand"
  WriteRegStr HKCU "${UNINSTALL}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL}" "Publisher" "Nexttek"
  WriteRegStr HKCU "${UNINSTALL}" "DisplayIcon" "$INSTDIR\skyhand-app.exe"
  WriteRegStr HKCU "${UNINSTALL}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINSTALL}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL}" "NoRepair" 1
SectionEnd

; Settings, saved tasks and models in %LOCALAPPDATA%\com.nexttek.skyhand stay.
Section "Uninstall"
  !insertmacro StopSkyhand
  nsExec::Exec 'schtasks.exe /delete /tn SkyhandAgent /f'
  Pop $0
  ; Name each file. The user may have picked a folder with other contents.
  Delete "$INSTDIR\skyhand-app.exe"
  Delete "$INSTDIR\skyhand.exe"
  Delete "$INSTDIR\skyhand-daemon.exe"
  Delete "$INSTDIR\msvcp140.dll"
  Delete "$INSTDIR\vcruntime140.dll"
  Delete "$INSTDIR\vcruntime140_1.dll"
  Delete "$INSTDIR\LICENSE.txt"
  Delete "$INSTDIR\THIRD_PARTY_NOTICES.txt"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\Skyhand.lnk"
  DeleteRegKey HKCU "${UNINSTALL}"
  DeleteRegKey HKCU "Software\Nexttek\Skyhand"
SectionEnd
