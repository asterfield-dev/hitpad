; SPDX-License-Identifier: Apache-2.0
; The hitpad installer for the current user, without administrator rights.
; Built by scripts/bundle-windows.sh, which also passes:
;   VERSION  0.1.0-alpha.1
;   NUMBERS  0.1.0.0
;   STAGE    folder with hitpad.exe, hitpad.com and LICENSES.txt
;   STRINGS  languages and translations, scripts/i18n.py makes them from the .po files
;   OUT      where to put the installer
; Paths use backslashes: makensis on Linux converts them, on Windows it rejects forward ones.

Unicode true
SetCompressor /SOLID lzma
!include MUI2.nsh
!include LogicLib.nsh
!include WinVer.nsh
!include x64.nsh
!include FileFunc.nsh

Name "hitpad"
OutFile "${OUT}"
InstallDir "$LOCALAPPDATA\Programs\hitpad"
RequestExecutionLevel user
ManifestSupportedOS Win10
ManifestDPIAware true
BrandingText " "
ShowInstDetails nevershow
ShowUninstDetails nevershow
AutoCloseWindow true

VIProductVersion "${NUMBERS}"
VIFileVersion "${NUMBERS}"
VIAddVersionKey /LANG=0 "ProductName" "hitpad"
VIAddVersionKey /LANG=0 "FileDescription" "hitpad setup"
VIAddVersionKey /LANG=0 "FileVersion" "${VERSION}"
VIAddVersionKey /LANG=0 "ProductVersion" "${VERSION}"
VIAddVersionKey /LANG=0 "CompanyName" "Asterfield"
VIAddVersionKey /LANG=0 "LegalCopyright" "Copyright 2026 Asterfield"

!define EXE "$INSTDIR\hitpad.exe"
; hitpad for a terminal, see crates/app/src/console.rs.
!define COM "$INSTDIR\hitpad.com"
!define DATA "$APPDATA\hitpad"
!define LINK_MENU "$SMPROGRAMS\hitpad.lnk"
!define LINK_DESKTOP "$DESKTOP\hitpad.lnk"
!define KEY_RUN "Software\Microsoft\Windows\CurrentVersion\Run"
!define KEY_UNINSTALL "Software\Microsoft\Windows\CurrentVersion\Uninstall\hitpad"
!define KEY_OPEN_WITH "Software\Classes\Applications\hitpad.exe"
; Word for word as in crates/platform/src/autostart.rs: the switch in settings sees the same entry.
!define RUN_COMMAND '"${EXE}" --hidden'

Var Upgrade     ; 1 if hitpad is already installed
Var WasRunning  ; 1 if it had to be closed
Var WantDesktop
Var WantLogin
Var WantFiles
Var Launch
Var Purge       ; uninstall: 1 if the sounds go too
Var Box1
Var Box2
Var Box3

!define MUI_ICON "assets\icon.ico"
!define MUI_UNICON "assets\icon.ico"

Page custom OptionsShow OptionsLeave
!insertmacro MUI_PAGE_INSTFILES
Page custom DoneShow DoneLeave
UninstPage custom un.AskShow un.AskLeave
!insertmacro MUI_UNPAGE_INSTFILES

; The system picks the language; if it is not here, the first in the list is used, English.
!include "${STRINGS}"

; The source of strings for scripts/i18n.py: one line each, no "" quotes inside.
!macro TEXT id en
    LangString ${id} ${LANG_ENGLISH} "${en}"
!macroend
!insertmacro TEXT TITLE "Install hitpad ${VERSION}"
; i18n: Below the title, one short line
!insertmacro TEXT SUBTITLE "For the current user, no administrator rights needed"
; i18n: $INSTDIR is a path like C:\Users\Ann\AppData\Local\Programs\hitpad
!insertmacro TEXT FOLDER "Folder: $INSTDIR"
!insertmacro TEXT CLOSES "hitpad is already installed and will be updated. If it is running, setup closes it."
; i18n: Checkbox
!insertmacro TEXT ON_DESKTOP "Desktop shortcut"
; i18n: Checkbox. The tray is the row of small icons near the clock
!insertmacro TEXT ON_LOGIN "Start with Windows, in the tray"
; i18n: Checkbox. “Open with” is the item in the right-click menu of a file, use the words Windows uses
!insertmacro TEXT ON_FILES "Add to “Open with” for audio files"
!insertmacro TEXT DONE_TITLE "hitpad is installed"
!insertmacro TEXT DONE_SUBTITLE "You can find it in the Start menu"
; i18n: Checkbox: start the program after setup closes
!insertmacro TEXT RUN_NOW "Run hitpad"
; i18n: Button, closes setup
!insertmacro TEXT FINISH "Finish"
!insertmacro TEXT NEEDS "hitpad needs 64-bit Windows 10 or later."
; i18n: The buttons below are Retry and Cancel. “It” is the hitpad program
!insertmacro TEXT LOCKED "hitpad is still running and its files cannot be replaced. Close it and try again."
!insertmacro TEXT UN_TITLE "Uninstall hitpad"
!insertmacro TEXT UN_SUBTITLE "The program and its shortcuts will be removed"
; i18n: Checkbox, off by default
!insertmacro TEXT UN_PURGE "Also delete my sounds and settings"
; i18n: Below the checkbox about sounds and settings. ${DATA} is a path
!insertmacro TEXT UN_WHERE "They are kept in ${DATA}"

; ---- The running program ----

; For an install without pages. hitpad that updates itself closes first and says with /START= what to
; open afterwards: window, tray or nothing, see crates/platform/src/update/windows.rs. Otherwise a
; hitpad that had to be closed comes back: nobody must be left without a microphone.
!macro START_AGAIN
    ${GetParameters} $0
    ClearErrors
    ${GetOptions} $0 "/START=" $1
    ${If} ${Errors}
    ${AndIf} $WasRunning == 1
        StrCpy $1 "tray"
    ${EndIf}
    ${If} $1 == "window"
        Exec '"${EXE}"'
    ${ElseIf} $1 == "tray"
        Exec '"${EXE}" --hidden'
    ${EndIf}
!macroend

!macro NOTHING
!macroend

; Asks hitpad to close and waits until Windows lets go of the file. If the file is still held
; after 10 seconds, a silent install stops with code 1. `otherwise` is a macro for that moment.
!macro CLOSE_RUNNING otherwise
    StrCpy $WasRunning 0
    ${If} ${FileExists} "${EXE}"
        ClearErrors
        ExecWait '"${EXE}" quit' $0
        ${IfNot} ${Errors}
        ${AndIf} $0 == 0
            StrCpy $WasRunning 1
        ${EndIf}
        ${Do}
            StrCpy $1 0
            ${Do}
                ClearErrors
                FileOpen $0 "${EXE}" a
                ${IfNot} ${Errors}
                    FileClose $0
                    ${ExitDo}
                ${EndIf}
                IntOp $1 $1 + 1
                Sleep 100
            ${LoopUntil} $1 >= 100
            ${If} $1 < 100
                ${ExitDo}
            ${EndIf}
            ${If} ${Cmd} `MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "$(LOCKED)" /SD IDCANCEL IDCANCEL`
                !insertmacro ${otherwise}
                SetErrorLevel 1
                Quit
            ${EndIf}
        ${Loop}
    ${EndIf}
!macroend

; ---- Pages ----

!macro BUTTON id text
    GetDlgItem $0 $HWNDPARENT ${id}
    SendMessage $0 ${WM_SETTEXT} 0 "STR:${text}"
!macroend

!macro CHECKBOX var y text state
    ${NSD_CreateCheckbox} 0 ${y}u 100% 18u "${text}"
    Pop ${var}
    ${NSD_SetState} ${var} ${state}
!macroend

Function OptionsShow
    !insertmacro MUI_HEADER_TEXT "$(TITLE)" "$(SUBTITLE)"
    nsDialogs::Create 1018
    Pop $0
    !insertmacro CHECKBOX $Box1 0 "$(ON_DESKTOP)" $WantDesktop
    !insertmacro CHECKBOX $Box2 20 "$(ON_LOGIN)" $WantLogin
    !insertmacro CHECKBOX $Box3 40 "$(ON_FILES)" $WantFiles
    ${NSD_CreateLabel} 0 68u 100% 20u "$(FOLDER)"
    Pop $0
    ${If} $Upgrade == 1
        ${NSD_CreateLabel} 0 92u 100% 30u "$(CLOSES)"
        Pop $0
    ${EndIf}
    !insertmacro BUTTON 1 "$(^InstallBtn)"
    nsDialogs::Show
FunctionEnd

Function OptionsLeave
    ${NSD_GetState} $Box1 $WantDesktop
    ${NSD_GetState} $Box2 $WantLogin
    ${NSD_GetState} $Box3 $WantFiles
FunctionEnd

Function DoneShow
    !insertmacro MUI_HEADER_TEXT "$(DONE_TITLE)" "$(DONE_SUBTITLE)"
    nsDialogs::Create 1018
    Pop $0
    !insertmacro CHECKBOX $Box1 0 "$(RUN_NOW)" 1
    !insertmacro BUTTON 1 "$(FINISH)"
    ; There is nothing left to go back to or to cancel.
    GetDlgItem $0 $HWNDPARENT 2
    ShowWindow $0 ${SW_HIDE}
    GetDlgItem $0 $HWNDPARENT 3
    ShowWindow $0 ${SW_HIDE}
    nsDialogs::Show
FunctionEnd

Function DoneLeave
    ${NSD_GetState} $Box1 $Launch
    ${If} $Launch == 1
        Exec '"${EXE}"'
    ${EndIf}
FunctionEnd

Function un.AskShow
    !insertmacro MUI_HEADER_TEXT "$(UN_TITLE)" "$(UN_SUBTITLE)"
    nsDialogs::Create 1018
    Pop $0
    ${If} ${FileExists} "${DATA}\*.*"
        !insertmacro CHECKBOX $Box1 0 "$(UN_PURGE)" 0
        ${NSD_CreateLabel} 0 24u 100% 30u "$(UN_WHERE)"
        Pop $0
    ${EndIf}
    !insertmacro BUTTON 1 "$(^UninstallBtn)"
    nsDialogs::Show
FunctionEnd

Function un.AskLeave
    ${If} $Box1 != ""
        ${NSD_GetState} $Box1 $Purge
    ${EndIf}
FunctionEnd

; ---- Install ----

Function .onInit
    ${IfNot} ${RunningX64}
    ${OrIfNot} ${AtLeastWin10}
        MessageBox MB_OK|MB_ICONSTOP "$(NEEDS)" /SD IDOK
        SetErrorLevel 1
        Quit
    ${EndIf}
    SetShellVarContext current

    ; hitpad itself is the face of the installer: its window asks, shows and calls this file again
    ; with /S. Where the window does not open, the pages below do the work.
    ${IfNot} ${Silent}
        InitPluginsDir
        File "/oname=$PLUGINSDIR\hitpad.exe" "${STAGE}\hitpad.exe"
        ClearErrors
        ExecWait '"$PLUGINSDIR\hitpad.exe" --setup "$EXEPATH"' $0
        ${IfNot} ${Errors}
        ${AndIf} $0 == 0
            Quit
        ${EndIf}
    ${EndIf}

    ; Checkboxes: on update they show what is set now. On a first install only “Open with”
    ; is on: it shows nothing until someone asks for it.
    StrCpy $Upgrade 0
    StrCpy $WantDesktop 0
    StrCpy $WantLogin 0
    StrCpy $WantFiles 1
    ReadRegStr $0 HKCU "${KEY_UNINSTALL}" "InstallLocation"
    ${If} $0 != ""
        StrCpy $Upgrade 1
        ; A folder given with the /D switch is not changed.
        ${If} $INSTDIR == "$LOCALAPPDATA\Programs\hitpad"
            StrCpy $INSTDIR $0
        ${EndIf}
        ${If} ${FileExists} "${LINK_DESKTOP}"
            StrCpy $WantDesktop 1
        ${EndIf}
        ReadRegStr $0 HKCU "${KEY_OPEN_WITH}\shell\open\command" ""
        ${If} $0 == ""
            StrCpy $WantFiles 0
        ${EndIf}
    ${EndIf}
    ReadRegStr $0 HKCU "${KEY_RUN}" "hitpad"
    ${If} $0 == '${RUN_COMMAND}'
        StrCpy $WantLogin 1
    ${EndIf}
FunctionEnd

!macro FILE_TYPE extension
    WriteRegStr HKCU "${KEY_OPEN_WITH}\SupportedTypes" "${extension}" ""
!macroend

; Explorer rereads the list of programs at once, not after the next sign-in.
!macro REFRESH_OPEN_WITH
    System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
!macroend

Section
    SetDetailsPrint none
    !insertmacro CLOSE_RUNNING START_AGAIN
    SetOutPath $INSTDIR
    File "/oname=hitpad.exe" "${STAGE}\hitpad.exe"
    File "/oname=hitpad.com" "${STAGE}\hitpad.com"
    File "/oname=LICENSES.txt" "${STAGE}\LICENSES.txt"
    WriteUninstaller "$INSTDIR\uninstall.exe"

    CreateShortcut "${LINK_MENU}" "${EXE}"
    ${If} $WantDesktop == 1
        CreateShortcut "${LINK_DESKTOP}" "${EXE}"
    ${ElseIf} $Upgrade == 1
        Delete "${LINK_DESKTOP}"
    ${EndIf}

    ; Someone else's entry (a portable copy) is left alone until the box is checked.
    ReadRegStr $0 HKCU "${KEY_RUN}" "hitpad"
    ${If} $WantLogin == 1
        WriteRegStr HKCU "${KEY_RUN}" "hitpad" '${RUN_COMMAND}'
    ${ElseIf} $0 == '${RUN_COMMAND}'
        DeleteRegValue HKCU "${KEY_RUN}" "hitpad"
    ${EndIf}

    DeleteRegKey HKCU "${KEY_OPEN_WITH}"
    ${If} $WantFiles == 1
        WriteRegStr HKCU "${KEY_OPEN_WITH}" "FriendlyAppName" "hitpad"
        WriteRegStr HKCU "${KEY_OPEN_WITH}\shell\open\command" "" '"${EXE}" "%1"'
        ; Sound formats from crates/app/src/import.rs. hitpad reads video too, but in the menu
        ; of every clip it would be in the way.
        !insertmacro FILE_TYPE ".mp3"
        !insertmacro FILE_TYPE ".wav"
        !insertmacro FILE_TYPE ".ogg"
        !insertmacro FILE_TYPE ".oga"
        !insertmacro FILE_TYPE ".opus"
        !insertmacro FILE_TYPE ".flac"
        !insertmacro FILE_TYPE ".m4a"
        !insertmacro FILE_TYPE ".aac"
        !insertmacro FILE_TYPE ".aiff"
        !insertmacro FILE_TYPE ".aif"
        !insertmacro FILE_TYPE ".mka"
        !insertmacro FILE_TYPE ".caf"
    ${EndIf}
    !insertmacro REFRESH_OPEN_WITH

    WriteRegStr HKCU "${KEY_UNINSTALL}" "DisplayName" "hitpad"
    WriteRegStr HKCU "${KEY_UNINSTALL}" "DisplayVersion" "${VERSION}"
    WriteRegStr HKCU "${KEY_UNINSTALL}" "DisplayIcon" "${EXE}"
    WriteRegStr HKCU "${KEY_UNINSTALL}" "Publisher" "Asterfield"
    WriteRegStr HKCU "${KEY_UNINSTALL}" "InstallLocation" "$INSTDIR"
    WriteRegStr HKCU "${KEY_UNINSTALL}" "UninstallString" '"$INSTDIR\uninstall.exe"'
    WriteRegStr HKCU "${KEY_UNINSTALL}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
    WriteRegDWORD HKCU "${KEY_UNINSTALL}" "NoModify" 1
    WriteRegDWORD HKCU "${KEY_UNINSTALL}" "NoRepair" 1
    ${GetSize} "$INSTDIR" "/M=*.* /S=0K /G=0" $0 $1 $2
    WriteRegDWORD HKCU "${KEY_UNINSTALL}" "EstimatedSize" $0

    ${If} ${Silent}
        !insertmacro START_AGAIN
    ${EndIf}
SectionEnd

; ---- Uninstall ----

Function un.onInit
    SetShellVarContext current
    StrCpy $Purge 0
FunctionEnd

Section "Uninstall"
    SetDetailsPrint none
    !insertmacro CLOSE_RUNNING NOTHING
    ; The effect in the microphone is in Program Files: Windows asks for administrator rights.
    ; If refused, the effect stays, but without hitpad it does nothing.
    ${If} ${FileExists} "$PROGRAMFILES64\Hitpad Microphone\*.*"
        ExecWait '"${EXE}" --microphone-effect remove'
    ${EndIf}
    ; Only our own files: the folder may hold other files if it was chosen with /D.
    Delete "${EXE}"
    Delete "${COM}"
    Delete "$INSTDIR\LICENSES.txt"
    Delete "$INSTDIR\uninstall.exe"
    SetOutPath $TEMP
    RMDir "$INSTDIR"
    Delete "${LINK_MENU}"
    Delete "${LINK_DESKTOP}"

    ReadRegStr $0 HKCU "${KEY_RUN}" "hitpad"
    ${If} $0 == '${RUN_COMMAND}'
        DeleteRegValue HKCU "${KEY_RUN}" "hitpad"
    ${EndIf}
    DeleteRegKey HKCU "${KEY_OPEN_WITH}"
    !insertmacro REFRESH_OPEN_WITH
    DeleteRegKey HKCU "${KEY_UNINSTALL}"

    ${If} $Purge == 1
        RMDir /r "${DATA}"
    ${EndIf}
SectionEnd
