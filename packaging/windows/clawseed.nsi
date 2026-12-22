; ClawSeed ACP Agent - per-user Windows installer (NSIS 3.x)
Unicode true

!ifndef VERSION
  !define VERSION "0.0.0"
!endif
!ifndef BINARY
  !define BINARY "..\..\target\x86_64-pc-windows-gnu\release\clawseed.exe"
!endif
!ifndef VERSION4
  !define VERSION4 "0.7.6.0"
!endif
!ifndef OUTFILE
  !define OUTFILE "..\..\target\windows-dist\ClawSeed-Setup-${VERSION}-x64.exe"
!endif

!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "WinMessages.nsh"
!include "StrFunc.nsh"

${Using:StrFunc} StrStrAdv
${Using:StrFunc} UnStrRep

Name "ClawSeed ACP Agent"
OutFile "${OUTFILE}"
InstallDir "$LOCALAPPDATA\Programs\ClawSeed"
InstallDirRegKey HKCU "Software\ClawSeed\ACP" "InstallDir"
RequestExecutionLevel user
BrandingText "ClawSeed ACP Agent"

VIProductVersion "${VERSION4}"
VIAddVersionKey "ProductName" "ClawSeed ACP Agent"
VIAddVersionKey "CompanyName" "ClawSeed"
VIAddVersionKey "FileDescription" "ClawSeed ACP Agent for dsh-Go"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "ClawSeed"

!define MUI_ICON "..\..\assets\clawseed.ico"
!define MUI_UNICON "..\..\assets\clawseed.ico"
!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_SHOWREADME "$INSTDIR\README-Windows.txt"
!define MUI_FINISHPAGE_SHOWREADME_TEXT "Show setup and dsh-Go configuration instructions"
!define MUI_FINISHPAGE_SHOWREADME_NOTCHECKED

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "SimpChinese"

Section "ClawSeed" SecMain
  SectionIn RO
  SetOutPath "$INSTDIR"
  File "${BINARY}"
  File "README-Windows.txt"
  File "clawseed.toml.example"

  WriteUninstaller "$INSTDIR\uninstall.exe"

  WriteRegStr HKCU "Software\ClawSeed\ACP" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\ClawSeedACP" "DisplayName" "ClawSeed ACP Agent"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\ClawSeedACP" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\ClawSeedACP" "Publisher" "ClawSeed"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\ClawSeedACP" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\ClawSeedACP" "DisplayIcon" "$INSTDIR\clawseed.exe"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\ClawSeedACP" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\ClawSeedACP" "NoModify" 1
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\ClawSeedACP" "NoRepair" 1

  ; Add the install directory to the per-user PATH if it is not already present.
  ReadRegStr $0 HKCU "Environment" "Path"
  ${StrStrAdv} $1 "$0" "$INSTDIR" ">" "<" "1" "0" "0"
  ${If} $1 == ""
    ${If} $0 == ""
      StrCpy $0 "$INSTDIR"
    ${Else}
      StrCpy $2 $0 1 -1
      ${If} $2 == ";"
        StrCpy $0 "$0$INSTDIR"
      ${Else}
        StrCpy $0 "$0;$INSTDIR"
      ${EndIf}
    ${EndIf}
    WriteRegExpandStr HKCU "Environment" "Path" "$0"
  ${EndIf}

  ; Never overwrite an existing user configuration (which may contain credentials).
  CreateDirectory "$PROFILE\.clawseed"
  IfFileExists "$PROFILE\.clawseed\clawseed.toml" config_exists
    CopyFiles /SILENT "$INSTDIR\clawseed.toml.example" "$PROFILE\.clawseed\clawseed.toml"
  config_exists:
SectionEnd

Section "Uninstall"
  ; Remove this install directory from the per-user PATH.
  ReadRegStr $0 HKCU "Environment" "Path"
  ${If} $0 != ""
    ${UnStrRep} $1 "$0" "$INSTDIR;" ""
    ${If} $1 == "$0"
      ${UnStrRep} $1 "$0" ";$INSTDIR" ""
    ${EndIf}
    ${If} $1 == "$0"
      ${UnStrRep} $1 "$0" "$INSTDIR" ""
    ${EndIf}
    ${If} $1 != "$0"
      WriteRegExpandStr HKCU "Environment" "Path" "$1"
    ${EndIf}
  ${EndIf}

  Delete "$INSTDIR\clawseed.exe"
  Delete "$INSTDIR\README-Windows.txt"
  Delete "$INSTDIR\clawseed.toml.example"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  DeleteRegKey HKCU "Software\ClawSeed\ACP"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\ClawSeedACP"
  ; Keep %USERPROFILE%\.clawseed user configuration and workspace data.
SectionEnd
