; The installer of Renver for Windows, which winget can also run without
; anyone at the keyboard: renver-<version>-windows-x86_64-setup.exe /S
;
; It does what install.ps1 does, in the same places: the folder
; %LOCALAPPDATA%\Programs\Renver, a Start menu entry, an entry under Settings >
; Apps, and "Edit with Renver" in the right-click menu of videos. All of it
; is for one user only, so it needs no administrator. Either one updates what
; the other installed.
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

!define EXE "$INSTDIR\renver.exe"
!define STAGING "$LOCALAPPDATA\Programs\Renver.new"
!define RUN "Software\Microsoft\Windows\CurrentVersion\Run"
!define ENTRY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Renver"
!define MENU "Software\Classes\SystemFileAssociations\.mp4\shell\Renver"

Name "Renver"
OutFile "${OUT}"
InstallDir "$LOCALAPPDATA\Programs\Renver"
BrandingText "Renver ${VERSION}"
ShowInstDetails nevershow
ShowUninstDetails nevershow

VIProductVersion "${NUMBERS}"
VIAddVersionKey ProductName "Renver"
VIAddVersionKey ProductVersion "${VERSION}"
VIAddVersionKey FileVersion "${VERSION}"
VIAddVersionKey FileDescription "Renver Setup"
VIAddVersionKey CompanyName "zParik"
VIAddVersionKey LegalCopyright "GPL-3.0"

!define MUI_ICON "${ASSETS}/renver.ico"
!define MUI_UNICON "${ASSETS}/renver.ico"
!define MUI_WELCOMEFINISHPAGE_BITMAP "${ASSETS}/setup.bmp"
!define MUI_COMPONENTSPAGE_NODESC
!define MUI_ABORTWARNING
!define MUI_PAGE_CUSTOMFUNCTION_SHOW ShowChoices
!insertmacro MUI_PAGE_COMPONENTS
!define MUI_PAGE_CUSTOMFUNCTION_SHOW ShowProgress
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_TITLE "Renver ${VERSION} is ready"
!define MUI_FINISHPAGE_TEXT "CTRL+F10 saves a clip, CTRL+F8 takes a screenshot, and CTRL+F9 opens the settings over your game. Those are the default keys. Changed ones stay as they are."
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_TEXT "Start Renver now"
!define MUI_FINISHPAGE_RUN_FUNCTION Start
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE English

; Whether a Renver of this folder was running.
Var Ran
; Whether a Renver was in this folder when the installer started. Over one,
; the pages say "update" where they would say "install".
Var Update

Function ShowChoices
  ${If} $Update == 1
    !insertmacro MUI_HEADER_TEXT "Update Renver" "Choose what Renver sets up. What you chose before is ticked."
    GetDlgItem $0 $HWNDPARENT 1
    SendMessage $0 ${WM_SETTEXT} 0 "STR:Update"
    FindWindow $0 "#32770" "" $HWNDPARENT
    GetDlgItem $1 $0 1006
    SendMessage $1 ${WM_SETTEXT} 0 "STR:Renver is installed already. Tick what you want, then click Update."
    ; The label beside the list is one of two, depending on the page's layout.
    ${For} $1 1021 1022
      GetDlgItem $2 $0 $1
      System::Call 'user32::GetWindowTextW(p r2, w .r3, i ${NSIS_MAX_STRLEN})'
      ${If} $3 == "Select components to install:"
        SendMessage $2 ${WM_SETTEXT} 0 "STR:Components to update:"
      ${EndIf}
    ${Next}
  ${EndIf}
FunctionEnd

Function ShowProgress
  ${If} $Update == 1
    !insertmacro MUI_HEADER_TEXT "Updating" "Please wait while Renver is being updated."
  ${EndIf}
FunctionEnd

; What both the installer and the uninstaller need.
!macro Shared un

; Ends the Renver of this folder. It gets the time to finish a clip or a
; recording that it is writing. One that runs from another folder stays.
Function ${un}Stop
  StrCpy $Ran 0
  System::Call 'user32::FindWindowW(w "RenverTray", p 0) p .r0'
  ${If} $0 P= 0
    Return
  ${EndIf}
  System::Call 'user32::GetWindowThreadProcessId(p r0, *i .r1)'
  ; SYNCHRONIZE, PROCESS_QUERY_LIMITED_INFORMATION and PROCESS_TERMINATE.
  System::Call 'kernel32::OpenProcess(i 0x101001, i 0, i r1) p .r2'
  ${If} $2 P= 0
    Return
  ${EndIf}
  System::Call 'kernel32::QueryFullProcessImageNameW(p r2, i 0, w .r3, *i ${NSIS_MAX_STRLEN})'
  ${If} $3 == "${EXE}"
    StrCpy $Ran 1
    DetailPrint "Closing Renver"
    System::Call 'user32::PostMessageW(p r0, i ${WM_CLOSE}, p 0, p 0)'
    System::Call 'kernel32::WaitForSingleObject(p r2, i 15000) i .r4'
    ${If} $4 <> 0
      System::Call 'kernel32::TerminateProcess(p r2, i 1)'
      System::Call 'kernel32::WaitForSingleObject(p r2, i 5000)'
    ${EndIf}
  ${EndIf}
  System::Call 'kernel32::CloseHandle(p r2)'
FunctionEnd

; Through Explorer, so that Renver does not become an administrator when the
; installer is one.
Function ${un}Start
  Exec '"$WINDIR\explorer.exe" "${EXE}"'
FunctionEnd

; Gives up while a program of the folder still runs, such as one that
; compresses a video, and before anything is removed.
Function ${un}NeedFree
  StrCpy $1 0
  ${Do}
    StrCpy $2 ""
    !insertmacro CheckFree renver.exe
    !insertmacro CheckFree ffmpeg.exe
    !insertmacro CheckFree ffprobe.exe
    ${If} $2 == ""
      Return
    ${EndIf}
    IntOp $1 $1 + 1
    Sleep 250
  ${LoopUntil} $1 >= 20
  ${If} $Ran = 1
    Call ${un}Start
  ${EndIf}
  !insertmacro Fail "$2 is still in use, so nothing was changed. Close Renver, or wait until your video is compressed, and try again."
FunctionEnd

; Removes what a release puts into the folder, and nothing else in there.
Function ${un}RemoveOurs
  Delete "${EXE}"
  Delete "$INSTDIR\ffmpeg.exe"
  Delete "$INSTDIR\ffprobe.exe"
  Delete "$INSTDIR\av*.dll"
  Delete "$INSTDIR\sw*.dll"
  Delete "$INSTDIR\install.ps1"
  Delete "$INSTDIR\uninstall.exe"
  Delete "$INSTDIR\LICENSE.txt"
  RMDir /r "$INSTDIR\licenses"
FunctionEnd

!macroend

; A program that runs cannot be opened for writing.
!macro CheckFree name
  ${If} ${FileExists} "$INSTDIR\${name}"
    ClearErrors
    FileOpen $0 "$INSTDIR\${name}" a
    ${If} ${Errors}
      StrCpy $2 "${name}"
    ${Else}
      FileClose $0
    ${EndIf}
  ${EndIf}
!macroend

!macro Fail text
  SetOutPath "$TEMP"
  RMDir /r "${STAGING}"
  MessageBox MB_OK|MB_ICONSTOP "${text}" /SD IDOK
  SetErrorLevel 2
  Quit
!macroend

!insertmacro Shared ""
!insertmacro Shared "un."

Section "Renver"
  SectionIn RO

  ; Everything is unpacked before the old one goes.
  RMDir /r "${STAGING}"
  SetOutPath "${STAGING}"
  File /r /x install.ps1 "${FILES}/*"
  WriteUninstaller "${STAGING}\uninstall.exe"

  Call Stop
  Call NeedFree
  SetOutPath "$INSTDIR"
  Call RemoveOurs
  ClearErrors
  FindFirst $0 $1 "${STAGING}\*"
  ${DoWhile} $1 != ""
    ${If} $1 != "."
    ${AndIf} $1 != ".."
      Rename "${STAGING}\$1" "$INSTDIR\$1"
    ${EndIf}
    FindNext $0 $1
  ${Loop}
  FindClose $0
  ; It is only empty, and goes, when every file was moved.
  RMDir "${STAGING}"
  ${If} ${FileExists} "${STAGING}\*.*"
    !insertmacro Fail "The files of Renver could not be moved to $INSTDIR. Run the installer again."
  ${EndIf}

  CreateShortcut "$SMPROGRAMS\Renver.lnk" "${EXE}" "" "" "" "" "" "Instant replay for gamers"

  DeleteRegKey HKCU "${ENTRY}"
  WriteRegStr HKCU "${ENTRY}" DisplayName "Renver"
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

Section "Start Renver when you sign in" WithAutostart
SectionEnd

Section '"Edit with Renver" for videos' WithMenu
SectionEnd

; After the choices, which can also be to turn something off.
Section "-Choices"
  ${If} ${SectionIsSelected} ${WithAutostart}
    WriteRegStr HKCU "${RUN}" Renver '"${EXE}"'
  ${Else}
    DeleteRegValue HKCU "${RUN}" Renver
  ${EndIf}
  ${If} ${SectionIsSelected} ${WithMenu}
    ExecWait '"${EXE}" context-menu on'
  ${Else}
    ExecWait '"${EXE}" context-menu off'
  ${EndIf}
  ; With windows, the last page asks.
  ${If} ${Silent}
  ${AndIf} $Ran = 1
    Call Start
  ${EndIf}
SectionEnd

Function .onInit
  ${IfNot} ${IsNativeAMD64}
    !insertmacro Fail "Renver needs 64-bit Windows on an Intel or AMD processor."
  ${EndIf}
  ${IfNot} ${AtLeastBuild} 19041
    !insertmacro Fail "Renver needs Windows 10 version 2004 or newer."
  ${EndIf}
  ; An update keeps what was chosen before.
  StrCpy $Update 0
  ${If} ${FileExists} "${EXE}"
    StrCpy $Update 1
    ReadRegStr $0 HKCU "${RUN}" Renver
    ${If} $0 == ""
      !insertmacro UnselectSection ${WithAutostart}
    ${EndIf}
    ReadRegStr $0 HKCU "${MENU}" MUIVerb
    ${If} $0 == ""
      !insertmacro UnselectSection ${WithMenu}
    ${EndIf}
  ${ElseIf} ${Silent}
    ; Nobody was asked.
    !insertmacro UnselectSection ${WithAutostart}
  ${EndIf}
FunctionEnd

Section "un.Renver"
  SetOutPath "$TEMP"
  Call un.Stop
  Call un.NeedFree
  ${If} ${FileExists} "${EXE}"
    ExecWait '"${EXE}" context-menu off'
  ${EndIf}
  DeleteRegValue HKCU "${RUN}" Renver
  Delete "$SMPROGRAMS\Renver.lnk"
  Call un.RemoveOurs
  RMDir "$INSTDIR"
  DeleteRegKey HKCU "${ENTRY}"
SectionEnd
