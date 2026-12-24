; Установщик kvak для текущего пользователя, без прав администратора.
; Собирает scripts/bundle-windows.sh, он же передаёт:
;   VERSION  0.1.0-alpha.1
;   NUMBERS  0.1.0.0
;   STAGE    папка с kvak.exe, kvak.com и LICENSES.txt
;   STRINGS  языки и переводы, их собирает scripts/i18n.py из файлов .po
;   OUT      куда положить установщик
; Пути с обратной косой: makensis на Linux переводит их сам, на Windows прямую не понимает.

Unicode true
SetCompressor /SOLID lzma
!include MUI2.nsh
!include LogicLib.nsh
!include WinVer.nsh
!include x64.nsh
!include FileFunc.nsh

Name "kvak"
OutFile "${OUT}"
InstallDir "$LOCALAPPDATA\Programs\kvak"
RequestExecutionLevel user
ManifestSupportedOS Win10
ManifestDPIAware true
BrandingText " "
ShowInstDetails nevershow
ShowUninstDetails nevershow
AutoCloseWindow true

VIProductVersion "${NUMBERS}"
VIFileVersion "${NUMBERS}"
VIAddVersionKey /LANG=0 "ProductName" "kvak"
VIAddVersionKey /LANG=0 "FileDescription" "kvak setup"
VIAddVersionKey /LANG=0 "FileVersion" "${VERSION}"
VIAddVersionKey /LANG=0 "ProductVersion" "${VERSION}"
VIAddVersionKey /LANG=0 "CompanyName" "Asterfield"
VIAddVersionKey /LANG=0 "LegalCopyright" "Copyright 2026 Asterfield"

!define EXE "$INSTDIR\kvak.exe"
; kvak для терминала, см. crates/app/src/console.rs.
!define COM "$INSTDIR\kvak.com"
!define DATA "$APPDATA\kvak"
!define LINK_MENU "$SMPROGRAMS\kvak.lnk"
!define LINK_DESKTOP "$DESKTOP\kvak.lnk"
!define KEY_RUN "Software\Microsoft\Windows\CurrentVersion\Run"
!define KEY_UNINSTALL "Software\Microsoft\Windows\CurrentVersion\Uninstall\kvak"
!define KEY_OPEN_WITH "Software\Classes\Applications\kvak.exe"
; Слово в слово как в crates/platform/src/autostart.rs: переключатель в настройках видит ту же запись.
!define RUN_COMMAND '"${EXE}" --hidden'

Var Upgrade     ; 1, если kvak уже стоит
Var WasRunning  ; 1, если его пришлось закрыть
Var WantDesktop
Var WantLogin
Var WantFiles
Var Launch
Var Purge       ; удаление: 1, если вместе со звуками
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

; Язык выбирает система; чьего языка нет, тому достаётся первый в списке, английский.
!include "${STRINGS}"

; Источник строк для scripts/i18n.py: одна строка, внутри без кавычек "".
!macro TEXT id en
    LangString ${id} ${LANG_ENGLISH} "${en}"
!macroend
!insertmacro TEXT TITLE "Install kvak ${VERSION}"
; i18n: Below the title, one short line
!insertmacro TEXT SUBTITLE "For the current user, no administrator rights needed"
; i18n: $INSTDIR is a path like C:\Users\Ann\AppData\Local\Programs\kvak
!insertmacro TEXT FOLDER "Folder: $INSTDIR"
!insertmacro TEXT CLOSES "kvak is already installed and will be updated. If it is running, setup closes it."
; i18n: Checkbox
!insertmacro TEXT ON_DESKTOP "Desktop shortcut"
; i18n: Checkbox. The tray is the row of small icons near the clock
!insertmacro TEXT ON_LOGIN "Start with Windows, in the tray"
; i18n: Checkbox. “Open with” is the item in the right-click menu of a file, use the words Windows uses
!insertmacro TEXT ON_FILES "Add to “Open with” for audio files"
!insertmacro TEXT DONE_TITLE "kvak is installed"
!insertmacro TEXT DONE_SUBTITLE "You can find it in the Start menu"
; i18n: Checkbox: start the program after setup closes
!insertmacro TEXT RUN_NOW "Run kvak"
; i18n: Button, closes setup
!insertmacro TEXT FINISH "Finish"
!insertmacro TEXT NEEDS "kvak needs 64-bit Windows 10 or later."
; i18n: The buttons below are Retry and Cancel. “It” is the kvak program
!insertmacro TEXT LOCKED "kvak is still running and its files cannot be replaced. Close it and try again."
!insertmacro TEXT UN_TITLE "Uninstall kvak"
!insertmacro TEXT UN_SUBTITLE "The program and its shortcuts will be removed"
; i18n: Checkbox, off by default
!insertmacro TEXT UN_PURGE "Also delete my sounds and settings"
; i18n: Below the checkbox about sounds and settings. ${DATA} is a path
!insertmacro TEXT UN_WHERE "They are kept in ${DATA}"

; ---- Работающая программа ----

; Просит kvak закрыться и ждёт, пока Windows отпустит файл. Файл, который не
; отпустили за 10 секунд, в тихом режиме прерывает установку с кодом 1.
!macro CLOSE_RUNNING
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
                SetErrorLevel 1
                Quit
            ${EndIf}
        ${Loop}
    ${EndIf}
!macroend

; ---- Страницы ----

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
    ; Назад и отменять уже нечего.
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

; ---- Установка ----

Function .onInit
    ${IfNot} ${RunningX64}
    ${OrIfNot} ${AtLeastWin10}
        MessageBox MB_OK|MB_ICONSTOP "$(NEEDS)" /SD IDOK
        SetErrorLevel 1
        Quit
    ${EndIf}
    SetShellVarContext current

    ; Галочки: при обновлении то, что есть сейчас. Впервые включено только «Открыть с
    ; помощью»: оно ничего не показывает, пока о нём не спросят.
    StrCpy $Upgrade 0
    StrCpy $WantDesktop 0
    StrCpy $WantLogin 0
    StrCpy $WantFiles 1
    ReadRegStr $0 HKCU "${KEY_UNINSTALL}" "InstallLocation"
    ${If} $0 != ""
        StrCpy $Upgrade 1
        ; Папку, заданную ключом /D, не меняем.
        ${If} $INSTDIR == "$LOCALAPPDATA\Programs\kvak"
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
    ReadRegStr $0 HKCU "${KEY_RUN}" "kvak"
    ${If} $0 == '${RUN_COMMAND}'
        StrCpy $WantLogin 1
    ${EndIf}
FunctionEnd

!macro FILE_TYPE extension
    WriteRegStr HKCU "${KEY_OPEN_WITH}\SupportedTypes" "${extension}" ""
!macroend

; Проводник перечитывает список программ сразу, а не после следующего входа.
!macro REFRESH_OPEN_WITH
    System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
!macroend

Section
    SetDetailsPrint none
    !insertmacro CLOSE_RUNNING
    SetOutPath $INSTDIR
    File "/oname=kvak.exe" "${STAGE}\kvak.exe"
    File "/oname=kvak.com" "${STAGE}\kvak.com"
    File "/oname=LICENSES.txt" "${STAGE}\LICENSES.txt"
    WriteUninstaller "$INSTDIR\uninstall.exe"

    CreateShortcut "${LINK_MENU}" "${EXE}"
    ${If} $WantDesktop == 1
        CreateShortcut "${LINK_DESKTOP}" "${EXE}"
    ${ElseIf} $Upgrade == 1
        Delete "${LINK_DESKTOP}"
    ${EndIf}

    ; Чужую запись (портативной копии) не трогаем, пока галочку не поставили.
    ReadRegStr $0 HKCU "${KEY_RUN}" "kvak"
    ${If} $WantLogin == 1
        WriteRegStr HKCU "${KEY_RUN}" "kvak" '${RUN_COMMAND}'
    ${ElseIf} $0 == '${RUN_COMMAND}'
        DeleteRegValue HKCU "${KEY_RUN}" "kvak"
    ${EndIf}

    DeleteRegKey HKCU "${KEY_OPEN_WITH}"
    ${If} $WantFiles == 1
        WriteRegStr HKCU "${KEY_OPEN_WITH}" "FriendlyAppName" "kvak"
        WriteRegStr HKCU "${KEY_OPEN_WITH}\shell\open\command" "" '"${EXE}" "%1"'
        ; Звуковые форматы из crates/app/src/import.rs. Видео kvak тоже понимает, но в меню
        ; каждого ролика он был бы лишним.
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

    WriteRegStr HKCU "${KEY_UNINSTALL}" "DisplayName" "kvak"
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

    ; Тихое обновление не должно оставить человека без микрофона.
    ${If} ${Silent}
    ${AndIf} $WasRunning == 1
        Exec '"${EXE}" --hidden'
    ${EndIf}
SectionEnd

; ---- Удаление ----

Function un.onInit
    SetShellVarContext current
    StrCpy $Purge 0
FunctionEnd

Section "Uninstall"
    SetDetailsPrint none
    !insertmacro CLOSE_RUNNING
    ; Эффект в микрофоне лежит в Program Files: Windows спросит права администратора. Откажут,
    ; он останется, но без kvak ничего не делает.
    ${If} ${FileExists} "$PROGRAMFILES64\Kvak Microphone\*.*"
        ExecWait '"${EXE}" --microphone-effect remove'
    ${EndIf}
    ; Только свои файлы: в папке могут лежать чужие, если её выбрали ключом /D.
    Delete "${EXE}"
    Delete "${COM}"
    Delete "$INSTDIR\LICENSES.txt"
    Delete "$INSTDIR\uninstall.exe"
    SetOutPath $TEMP
    RMDir "$INSTDIR"
    Delete "${LINK_MENU}"
    Delete "${LINK_DESKTOP}"

    ReadRegStr $0 HKCU "${KEY_RUN}" "kvak"
    ${If} $0 == '${RUN_COMMAND}'
        DeleteRegValue HKCU "${KEY_RUN}" "kvak"
    ${EndIf}
    DeleteRegKey HKCU "${KEY_OPEN_WITH}"
    !insertmacro REFRESH_OPEN_WITH
    DeleteRegKey HKCU "${KEY_UNINSTALL}"

    ${If} $Purge == 1
        RMDir /r "${DATA}"
    ${EndIf}
SectionEnd
