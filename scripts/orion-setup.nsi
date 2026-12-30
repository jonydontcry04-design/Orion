; ORION per-user Windows installer (NSIS 3.x / MUI2)
; Built by scripts\build-release.ps1 with:
;   /DVERSION=x.y.z /DPAYLOAD=<staged-orion-win64-dir> /DICON=<icon.ico> /DOUTFILE=<ORION-Setup.exe>
;   /DUNINSTALL_FILES=<generated list of Delete lines, one per shipped file>
;
; Installs into %LOCALAPPDATA%\ORION (no admin / UAC required).
;
; Exit codes in silent mode (/S):
;   0 installed             12 ORION is running          13 the folder is not writable
;   14 another copy of ORION is registered in a different folder
;   15 unsupported system   16 another ORION Setup is already running
;   17 the installed version could not be removed, or a file could not be written:
;      the installation is left marked as incomplete and setup repairs it when run again
; (1 and 2 are NSIS's own codes for a cancelled or aborted setup.)
;
; What the uninstaller removes: the files this installer shipped, its shortcuts,
; its registry entries and its own temporary folders. It never removes saves,
; settings, caches, mods, downloaded runtimes or anything else the user added.

Unicode True

!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "WinVer.nsh"
!include "x64.nsh"
!include "FileFunc.nsh"

!ifndef VERSION
  !error "VERSION must be defined (/DVERSION=x.y.z)"
!endif
!ifndef PAYLOAD
  !error "PAYLOAD must be defined (/DPAYLOAD=path)"
!endif
!ifndef ICON
  !error "ICON must be defined (/DICON=path)"
!endif
!ifndef OUTFILE
  !error "OUTFILE must be defined (/DOUTFILE=path)"
!endif
!ifndef UNINSTALL_FILES
  !error "UNINSTALL_FILES must be defined (/DUNINSTALL_FILES=path)"
!endif

!define APP_NAME "ORION"
!define PUBLISHER "ORION Platform"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_NAME}"
!define APP_KEY "Software\${APP_NAME}"
!define PARTIAL_MARKER ".orion-install.partial"
!define SETUP_MUTEX "Local\ORION-Setup"
!define WEBVIEW2_KEY "Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"

Name "${APP_NAME} ${VERSION}"
OutFile "${OUTFILE}"
InstallDir "$LOCALAPPDATA\${APP_NAME}"
InstallDirRegKey HKCU "${APP_KEY}" "InstallDir"
RequestExecutionLevel user
SetCompressor /SOLID lzma
ShowInstDetails show
ShowUnInstDetails show
BrandingText "Instalador de ${APP_NAME} ${VERSION}"

; A version resource takes four numbers: a beta or candidate suffix stays out of it.
!ifndef VERSION_NUMBERS
  !define VERSION_NUMBERS "${VERSION}"
!endif
VIProductVersion "${VERSION_NUMBERS}.0"
VIAddVersionKey "ProductName" "${APP_NAME}"
VIAddVersionKey "CompanyName" "${PUBLISHER}"
VIAddVersionKey "FileDescription" "Instalador de ${APP_NAME}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "OriginalFilename" "ORION-Setup.exe"
VIAddVersionKey "LegalCopyright" "GPL-3.0-or-later. Los avisos de terceros están en la carpeta licenses."

; Modern UI configuration
!define MUI_ABORTWARNING
!define MUI_ICON "${ICON}"
!define MUI_UNICON "${ICON}"
!define MUI_WELCOMEPAGE_TITLE "$(WelcomeTitle)"
!define MUI_WELCOMEPAGE_TEXT "$(WelcomeText)"
!define MUI_FINISHPAGE_RUN "$INSTDIR\orion-launcher.exe"
!define MUI_FINISHPAGE_RUN_TEXT "$(RunText)"
!define MUI_FINISHPAGE_NOAUTOCLOSE

!insertmacro MUI_PAGE_WELCOME
!define MUI_PAGE_CUSTOMFUNCTION_LEAVE DirectoryLeave
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_UNPAGE_FINISH

; Spanish is the language of setup whatever Windows uses; /LANG=1033 asks for English.
!insertmacro MUI_LANGUAGE "Spanish"
!insertmacro MUI_LANGUAGE "English"

LangString WelcomeTitle ${LANG_ENGLISH} "Install ${APP_NAME} ${VERSION}"
LangString WelcomeTitle ${LANG_SPANISH} "Instalar ${APP_NAME} ${VERSION}"
LangString WelcomeText ${LANG_ENGLISH} "This wizard installs ${APP_NAME} and its launcher into your user folder (no administrator rights needed).$\r$\n$\r$\nAn existing installation is updated in place. Your saves, settings, mods and downloaded runtimes are kept.$\r$\n$\r$\nAfter installation, launch ${APP_NAME} from your Desktop or Start Menu shortcut to set up your files."
LangString WelcomeText ${LANG_SPANISH} "Este asistente instala ${APP_NAME} y su launcher en tu carpeta de usuario (no necesita permisos de administrador).$\r$\n$\r$\nSi ya hay una instalación, se actualiza en el mismo lugar. Se conservan tus partidas, ajustes, mods y componentes descargados.$\r$\n$\r$\nAl terminar, abre ${APP_NAME} desde el acceso directo del Escritorio o del menú Inicio para configurar tus archivos."
LangString RunText ${LANG_ENGLISH} "Launch ${APP_NAME}"
LangString RunText ${LANG_SPANISH} "Abrir ${APP_NAME}"
LangString Unsupported ${LANG_ENGLISH} "${APP_NAME} needs 64-bit Windows 10 or later."
LangString Unsupported ${LANG_SPANISH} "${APP_NAME} necesita Windows 10 de 64 bits o posterior."
LangString SetupRunning ${LANG_ENGLISH} "Another ${APP_NAME} Setup is already running."
LangString SetupRunning ${LANG_SPANISH} "Ya hay otro instalador de ${APP_NAME} abierto."
LangString AppRunning ${LANG_ENGLISH} "${APP_NAME} is running from this folder. Close the game and the launcher, then try again."
LangString AppRunning ${LANG_SPANISH} "${APP_NAME} está en ejecución desde esta carpeta. Cierra el juego y el launcher e inténtalo de nuevo."
LangString NotWritable ${LANG_ENGLISH} "Setup cannot write to this folder. Choose a folder inside your user profile, or one you have permission to change."
LangString NotWritable ${LANG_SPANISH} "El instalador no puede escribir en esta carpeta. Elige una carpeta dentro de tu perfil de usuario u otra en la que tengas permiso de escritura."
LangString Duplicate ${LANG_ENGLISH} "${APP_NAME} is already installed in:$\r$\n$0$\r$\n$\r$\nInstalling into a second folder would leave two copies. Uninstall the existing one first, or install into that folder to update it."
LangString Duplicate ${LANG_SPANISH} "${APP_NAME} ya está instalado en:$\r$\n$0$\r$\n$\r$\nInstalarlo en otra carpeta dejaría dos copias. Desinstala primero la existente o instala en esa misma carpeta para actualizarla."
LangString Repairing ${LANG_ENGLISH} "A previous installation in this folder did not finish. Setup is repairing it."
LangString Repairing ${LANG_SPANISH} "Una instalación anterior en esta carpeta no llegó a terminar. El instalador la está reparando."
LangString NoWebView ${LANG_ENGLISH} "The Microsoft Edge WebView2 Runtime was not found. The ${APP_NAME} launcher needs it to open its window. Install it from Microsoft and start ${APP_NAME} again."
LangString NoWebView ${LANG_SPANISH} "No se encontró Microsoft Edge WebView2 Runtime. El launcher de ${APP_NAME} lo necesita para abrir su ventana. Instálalo desde Microsoft y vuelve a abrir ${APP_NAME}."
LangString KeptData ${LANG_ENGLISH} "Your saves, settings, caches, mods and downloaded runtimes were not removed."
LangString KeptData ${LANG_SPANISH} "No se eliminaron tus partidas, ajustes, cachés, mods ni componentes descargados."

; Shows a message, or only records the exit code when silent, then stops.
!macro Refuse TEXT CODE
  ${IfNot} ${Silent}
    MessageBox MB_OK|MB_ICONSTOP "${TEXT}"
  ${EndIf}
  SetErrorLevel ${CODE}
  Abort
!macroend

; Sets $R9 to "1" when a program in $INSTDIR is running: Windows refuses to
; open a running executable for writing. (A variable, because testing the
; error flag also clears it.)
!macro CheckRunning
  StrCpy $R9 "0"
  ${If} ${FileExists} "$INSTDIR\orion.exe"
    ClearErrors
    FileOpen $1 "$INSTDIR\orion.exe" a
    ${If} ${Errors}
      StrCpy $R9 "1"
    ${Else}
      FileClose $1
    ${EndIf}
  ${EndIf}
  ${If} ${FileExists} "$INSTDIR\orion-launcher.exe"
    ClearErrors
    FileOpen $1 "$INSTDIR\orion-launcher.exe" a
    ${If} ${Errors}
      StrCpy $R9 "1"
    ${Else}
      FileClose $1
    ${EndIf}
  ${EndIf}
!macroend

; Removes this product's own temporary folders (an interrupted update or
; rollback) from $INSTDIR. Nothing else matches these names.
!macro RemoveTemporary
  FindFirst $2 $3 "$INSTDIR\.orion-*"
  ${DoWhile} $3 != ""
    ${If} ${FileExists} "$INSTDIR\$3\*.*"
      RMDir /r "$INSTDIR\$3"
    ${Else}
      Delete "$INSTDIR\$3"
    ${EndIf}
    FindNext $2 $3
  ${Loop}
  FindClose $2
!macroend

!macro ChooseLanguage
  StrCpy $LANGUAGE ${LANG_SPANISH}
  ${GetParameters} $R8
  ClearErrors
  ${GetOptions} $R8 "/LANG=" $R7
  ${If} $R7 == "${LANG_ENGLISH}"
    StrCpy $LANGUAGE ${LANG_ENGLISH}
  ${EndIf}
  ClearErrors
!macroend

Function .onInit
  !insertmacro ChooseLanguage
  ${IfNot} ${RunningX64}
  ${OrIfNot} ${AtLeastWin10}
    !insertmacro Refuse "$(Unsupported)" 15
  ${EndIf}
  System::Call 'kernel32::CreateMutex(p 0, i 0, t "${SETUP_MUTEX}") p .r1 ?e'
  Pop $0
  ${If} $0 = 183 ; ERROR_ALREADY_EXISTS
    !insertmacro Refuse "$(SetupRunning)" 16
  ${EndIf}
FunctionEnd

; One registered copy per user. Installing into the registered folder updates it.
Function CheckFolder
  ReadRegStr $0 HKCU "${APP_KEY}" "InstallDir"
  ${If} $0 != ""
  ${AndIf} $0 != $INSTDIR
  ${AndIf} ${FileExists} "$0\orion-launcher.exe"
    !insertmacro Refuse "$(Duplicate)" 14
  ${EndIf}
  !insertmacro CheckRunning
  ${If} $R9 == "1"
    !insertmacro Refuse "$(AppRunning)" 12
  ${EndIf}
  ; Prove the folder is writable before anything is changed in it.
  ClearErrors
  CreateDirectory "$INSTDIR"
  FileOpen $1 "$INSTDIR\.orion-write-test" w
  ${If} ${Errors}
    !insertmacro Refuse "$(NotWritable)" 13
  ${EndIf}
  FileClose $1
  Delete "$INSTDIR\.orion-write-test"
FunctionEnd

Function DirectoryLeave
  Call CheckFolder
FunctionEnd

Section "Install" SecInstall
  ; Silent installs skip the directory page, so check here as well.
  ${If} ${Silent}
    Call CheckFolder
  ${EndIf}

  ${If} ${FileExists} "$INSTDIR\${PARTIAL_MARKER}"
    DetailPrint "$(Repairing)"
  ${EndIf}
  FileOpen $1 "$INSTDIR\${PARTIAL_MARKER}" w
  FileWrite $1 "${VERSION}"
  FileClose $1

  ; Updating: let the installed version remove the files it shipped, so files
  ; this version no longer ships do not stay behind. Its uninstaller keeps
  ; every user file. `_?=` runs it in place and waits for it.
  ${If} ${FileExists} "$INSTDIR\Uninstall.exe"
    ExecWait '"$INSTDIR\Uninstall.exe" /S /UPDATE _?=$INSTDIR' $0
    ; It refuses while ORION runs (12). Copying over a version that was not
    ; removed would mix two versions: stop, the marker stays for the repair.
    ${If} $0 == 12
      SetErrorLevel 12
      Abort "$(Repairing)"
    ${ElseIf} $0 != 0
      SetErrorLevel 17
      Abort "$(Repairing)"
    ${EndIf}
  ${EndIf}
  !insertmacro RemoveTemporary
  FileOpen $1 "$INSTDIR\${PARTIAL_MARKER}" w
  FileWrite $1 "${VERSION}"
  FileClose $1

  SetOutPath "$INSTDIR"

  ; Copy only the release payload; never delete user-downloaded runtimes
  ; (dlss, fsr, streamline, D3D12, xess, mfg, mods, bindings.ini) on upgrade.
  ClearErrors
  File /r "${PAYLOAD}\*.*"
  ; A file that could not be written leaves a mixed installation: say so
  ; instead of registering it as complete. The marker stays for the repair.
  ${If} ${Errors}
    SetErrorLevel 17
    Abort "$(Repairing)"
  ${EndIf}

  ; Save install dir for future upgrades
  WriteRegStr HKCU "${APP_KEY}" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "${APP_KEY}" "Version" "${VERSION}"

  ; Write uninstaller and HKCU Add/Remove Programs metadata
  WriteUninstaller "$INSTDIR\Uninstall.exe"

  ; Size of the files this installer ships, in KB. Measuring $INSTDIR instead
  ; would walk every runtime, mod and cache the user keeps there, which takes
  ; minutes on an upgrade and delays the shortcuts and registry entries below.
  SectionGetSize ${SecInstall} $0

  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "${PUBLISHER}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\orion-launcher.exe,0"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL_KEY}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "EstimatedSize" $0

  ; Start Menu and Desktop shortcuts (WorkingDirectory = $INSTDIR)
  CreateDirectory "$SMPROGRAMS\${APP_NAME}"
  CreateShortCut "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk" "$INSTDIR\orion-launcher.exe" "" "$INSTDIR\orion-launcher.exe" 0
  ; The name it had before it was in Spanish.
  Delete "$SMPROGRAMS\${APP_NAME}\Uninstall ${APP_NAME}.lnk"
  CreateShortCut "$SMPROGRAMS\${APP_NAME}\Desinstalar ${APP_NAME}.lnk" "$INSTDIR\Uninstall.exe"
  CreateShortCut "$DESKTOP\${APP_NAME}.lnk" "$INSTDIR\orion-launcher.exe" "" "$INSTDIR\orion-launcher.exe" 0

  ; Everything is in place: the installation is complete.
  Delete "$INSTDIR\${PARTIAL_MARKER}"

  ; The launcher window needs the WebView2 runtime (part of Windows 11).
  SetRegView 64
  ReadRegStr $0 HKLM "SOFTWARE\WOW6432Node\${WEBVIEW2_KEY}" "pv"
  ${If} $0 == ""
    ReadRegStr $0 HKCU "Software\${WEBVIEW2_KEY}" "pv"
  ${EndIf}
  ${If} $0 == ""
  ${OrIf} $0 == "0.0.0.0"
    DetailPrint "$(NoWebView)"
    ${IfNot} ${Silent}
      MessageBox MB_OK|MB_ICONEXCLAMATION "$(NoWebView)"
    ${EndIf}
  ${EndIf}
SectionEnd

Function un.onInit
  !insertmacro ChooseLanguage
  !insertmacro CheckRunning
  ${If} $R9 == "1"
    !insertmacro Refuse "$(AppRunning)" 12
  ${EndIf}
FunctionEnd

Section "Uninstall"
  ; `/UPDATE` is passed by a newer installer: remove the shipped files only
  ; and leave the shortcuts and registry entries for it to rewrite.
  ${GetParameters} $R0
  ClearErrors
  ${GetOptions} $R0 "/UPDATE" $R1
  ${If} ${Errors}
    StrCpy $R2 "full"
  ${Else}
    StrCpy $R2 "update"
  ${EndIf}

  ${If} $R2 == "full"
    Delete "$DESKTOP\${APP_NAME}.lnk"
    Delete "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk"
    Delete "$SMPROGRAMS\${APP_NAME}\Uninstall ${APP_NAME}.lnk"
    Delete "$SMPROGRAMS\${APP_NAME}\Desinstalar ${APP_NAME}.lnk"
    RMDir "$SMPROGRAMS\${APP_NAME}"
  ${EndIf}

  ; Remove only files/folders installed by ORION (preserve user files if any)
  !include "${UNINSTALL_FILES}"
  !insertmacro RemoveTemporary
  ; The generated list ends by removing each shipped folder that is now empty.

  ${If} $R2 == "full"
    Delete "$INSTDIR\Uninstall.exe"
    RMDir "$INSTDIR"
    DeleteRegKey HKCU "${UNINSTALL_KEY}"
    DeleteRegKey HKCU "${APP_KEY}"
    DetailPrint "$(KeptData)"
  ${EndIf}
SectionEnd
