; The installer of Renver Clips for Windows, for one user and without an
; administrator. It has a folder and an entry under Settings > Apps of its own,
; so it comes and goes without Renver.
;
; setup.sh builds it and defines VERSION, NUMBERS, FILES, ASSETS, SIZE and OUT.

Unicode true
ManifestDPIAware true
RequestExecutionLevel user
SetCompressor /SOLID lzma
AllowSkipFiles off

!include MUI2.nsh
!include LogicLib.nsh
!include WinVer.nsh
!include x64.nsh

!define EXE "$INSTDIR\renver-clips.exe"
!define ENTRY "Software\Microsoft\Windows\CurrentVersion\Uninstall\RenverClips"

Name "Renver Clips"
OutFile "${OUT}"
InstallDir "$LOCALAPPDATA\Programs\Renver Clips"
BrandingText "Renver Clips ${VERSION}"
ShowInstDetails nevershow
ShowUninstDetails nevershow

VIProductVersion "${NUMBERS}"
VIAddVersionKey ProductName "Renver Clips"
VIAddVersionKey ProductVersion "${VERSION}"
VIAddVersionKey FileVersion "${VERSION}"
VIAddVersionKey FileDescription "Renver Clips Setup"
VIAddVersionKey CompanyName "zParik"
VIAddVersionKey LegalCopyright "GPL-3.0"

!define MUI_ICON "${ASSETS}/renver.ico"
!define MUI_UNICON "${ASSETS}/renver.ico"
!define MUI_WELCOMEFINISHPAGE_BITMAP "${ASSETS}/setup.bmp"
!define MUI_ABORTWARNING
!define MUI_PAGE_CUSTOMFUNCTION_SHOW ShowProgress
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_TITLE "Renver Clips is ready"
!define MUI_FINISHPAGE_TEXT "You find it in the Start menu."
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_TEXT "Open Renver Clips now"
!define MUI_FINISHPAGE_RUN_FUNCTION Start
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE English

; Whether a Renver Clips was in this folder when the installer started. Over
; one, the page says "updating".
Var Update

Function ShowProgress
  ${If} $Update == 1
    !insertmacro MUI_HEADER_TEXT "Updating" "Please wait while Renver Clips is being updated."
  ${EndIf}
FunctionEnd

; Through Explorer, so that it does not become an administrator when the
; installer is one.
Function Start
  Exec '"$WINDIR\explorer.exe" "${EXE}"'
FunctionEnd

; A program that runs cannot be opened for writing.
!macro NeedFree name
  ${If} ${FileExists} "$INSTDIR\${name}"
    ClearErrors
    FileOpen $0 "$INSTDIR\${name}" a
    ${If} ${Errors}
      MessageBox MB_OK|MB_ICONSTOP "Renver Clips is still open, so nothing was changed. Close it and try again." /SD IDOK
      SetErrorLevel 2
      Quit
    ${EndIf}
    FileClose $0
  ${EndIf}
!macroend

; What a release puts into the folder, and nothing else in there.
!macro RemoveOurs
  Delete "${EXE}"
  Delete "$INSTDIR\ffmpeg.exe"
  Delete "$INSTDIR\ffprobe.exe"
  Delete "$INSTDIR\libmpv-2.dll"
  Delete "$INSTDIR\av*.dll"
  Delete "$INSTDIR\sw*.dll"
  Delete "$INSTDIR\uninstall.exe"
  Delete "$INSTDIR\LICENSE.txt"
  Delete "$INSTDIR\licenses\*.*"
  RMDir "$INSTDIR\licenses"
!macroend

Section "Renver Clips"
  !insertmacro NeedFree renver-clips.exe
  !insertmacro NeedFree ffmpeg.exe
  !insertmacro RemoveOurs
  SetOutPath "$INSTDIR"
  File /r "${FILES}/*"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  CreateShortcut "$SMPROGRAMS\Renver Clips.lnk" "${EXE}" "" "" "" "" "" "Look through your game clips and trim them"

  WriteRegStr HKCU "${ENTRY}" DisplayName "Renver Clips"
  WriteRegStr HKCU "${ENTRY}" DisplayVersion "${VERSION}"
  WriteRegStr HKCU "${ENTRY}" Publisher "zParik"
  WriteRegStr HKCU "${ENTRY}" DisplayIcon "${EXE}"
  WriteRegStr HKCU "${ENTRY}" InstallLocation "$INSTDIR"
  WriteRegStr HKCU "${ENTRY}" URLInfoAbout "https://github.com/zParik/Renver"
  WriteRegStr HKCU "${ENTRY}" UninstallString '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${ENTRY}" QuietUninstallString '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${ENTRY}" EstimatedSize ${SIZE}
  WriteRegDWORD HKCU "${ENTRY}" NoModify 1
  WriteRegDWORD HKCU "${ENTRY}" NoRepair 1
SectionEnd

Function .onInit
  ${IfNot} ${IsNativeAMD64}
  ${OrIfNot} ${AtLeastBuild} 19041
    MessageBox MB_OK|MB_ICONSTOP "Renver Clips needs 64-bit Windows 10 version 2004 or newer, on an Intel or AMD processor." /SD IDOK
    SetErrorLevel 2
    Quit
  ${EndIf}
  StrCpy $Update 0
  ${If} ${FileExists} "${EXE}"
    StrCpy $Update 1
  ${EndIf}
FunctionEnd

; Clips, favorites and settings stay.
Section "un.Renver Clips"
  !insertmacro NeedFree renver-clips.exe
  !insertmacro NeedFree ffmpeg.exe
  SetOutPath "$TEMP"
  Delete "$SMPROGRAMS\Renver Clips.lnk"
  !insertmacro RemoveOurs
  RMDir "$INSTDIR"
  DeleteRegKey HKCU "${ENTRY}"
SectionEnd
