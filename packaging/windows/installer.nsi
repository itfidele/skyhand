; Per-user installer: no administrator rights, nothing outside the user's profile.
; makensis -DVERSION=0.2.0 -DNUMBERS=0.2.0.0 -DFILES=<dir> -DOUTPUT=<exe> installer.nsi
Unicode true
!include "MUI2.nsh"
!include "LogicLib.nsh"
!define UNINSTALL "Software\Microsoft\Windows\CurrentVersion\Uninstall\com.nexttek.skyhand"
!ifdef SIGN
  !uninstfinalize 'pwsh.exe -NoLogo -NoProfile -NonInteractive -File "${SIGN}" "%1"' = 0
!endif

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

; Never terminate a process by image name. An active task or locked file
; cancels the operation before any installed files are replaced or deleted.
!macro InUse
  MessageBox MB_OK|MB_ICONSTOP "Finish any active task, quit Skyhand from the tray, then try again." /SD IDOK
  SetErrorLevel 2
  Abort
!macroend

!macro RequireUnlocked NAME
  ${If} ${FileExists} "$INSTDIR\${NAME}"
    ClearErrors
    FileOpen $0 "$INSTDIR\${NAME}" a
    ${If} ${Errors}
      !insertmacro InUse
    ${EndIf}
    FileClose $0
  ${EndIf}
!macroend

!macro StopSkyhand
  ${If} ${FileExists} "$INSTDIR\skyhand-daemon.exe"
    ; Use the bundled command even when upgrading a version without this flag.
    InitPluginsDir
    SetOutPath "$PLUGINSDIR"
    File "${FILES}\skyhand-daemon.exe"
    File "${FILES}\*.dll"
    nsExec::Exec /TIMEOUT=20000 '"$PLUGINSDIR\skyhand-daemon.exe" --quit-if-idle'
    Pop $0
    ${If} $0 != "0"
      !insertmacro InUse
    ${EndIf}
  ${EndIf}
  !insertmacro RequireUnlocked "skyhand-app.exe"
  !insertmacro RequireUnlocked "skyhand-daemon.exe"
  !insertmacro RequireUnlocked "skyhand.exe"
!macroend

Section "Skyhand"
  ; Never overwrite another application's runtime or uninstaller.
  ${IfNot} ${FileExists} "$INSTDIR\skyhand-app.exe"
    ${If} ${FileExists} "$INSTDIR\*.exe"
    ${OrIf} ${FileExists} "$INSTDIR\*.dll"
    ${OrIf} ${FileExists} "$INSTDIR\LICENSE.txt"
    ${OrIf} ${FileExists} "$INSTDIR\THIRD_PARTY_NOTICES.txt"
      MessageBox MB_OK|MB_ICONSTOP "Choose a separate folder for Skyhand." /SD IDOK
      SetErrorLevel 2
      Abort
    ${EndIf}
  ${EndIf}
  !insertmacro StopSkyhand
  SetOutPath "$INSTDIR"
  SetOverwrite on
  File "${FILES}\*.*"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  CreateShortcut "$SMPROGRAMS\Skyhand.lnk" "$INSTDIR\skyhand-app.exe"
  WriteRegStr HKCU "Software\Nexttek\Skyhand" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL}" "DisplayName" "Skyhand"
  WriteRegStr HKCU "${UNINSTALL}" "Publisher" "Nexttek"
  WriteRegStr HKCU "${UNINSTALL}" "URLInfoAbout" "https://skyhand.nexttek.io"
  WriteRegStr HKCU "${UNINSTALL}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL}" "DisplayIcon" "$INSTDIR\skyhand-app.exe"
  WriteRegStr HKCU "${UNINSTALL}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINSTALL}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL}" "NoRepair" 1
SectionEnd

; Keep the user's settings, saved tasks and models.
Section "Uninstall"
  !insertmacro StopSkyhand
  nsExec::Exec '"$SYSDIR\schtasks.exe" /delete /tn SkyhandAgent /f'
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
