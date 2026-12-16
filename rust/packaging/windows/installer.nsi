; Antigravity Usage Monitor — Per-User Windows NSIS Installer
; Requires no Administrator privileges (installs into %LOCALAPPDATA%\AntigravityUsageMonitor).
; Build via:
;   makensis /DAPP_VERSION=0.7.0-alpha.1 /DEXE_PATH=..\..\target\release\antigravity-usage-monitor.exe /DOUT_FILE=..\..\dist\AntigravityUsageMonitor-setup.exe installer.nsi

Unicode true
!include "MUI2.nsh"

!ifndef APP_VERSION
  !define APP_VERSION "0.7.0-alpha.1"
!endif
!ifndef EXE_PATH
  !define EXE_PATH "..\..\target\release\antigravity-usage-monitor.exe"
!endif
!ifndef OUT_FILE
  !define OUT_FILE "..\..\dist\AntigravityUsageMonitor-v${APP_VERSION}-win64-setup.exe"
!endif

!define APP_NAME "Antigravity Usage Monitor"
!define EXE_NAME "antigravity-usage-monitor.exe"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\AntigravityUsageMonitor"
!define RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"
!define RUN_VALUE "AntigravityUsageMonitor"

Name "${APP_NAME} ${APP_VERSION}"
OutFile "${OUT_FILE}"
InstallDir "$LOCALAPPDATA\AntigravityUsageMonitor"
InstallDirRegKey HKCU "${UNINSTALL_KEY}" "InstallLocation"
RequestExecutionLevel user
SetCompressor /SOLID lzma

!define MUI_ABORTWARNING
!define MUI_ICON "..\..\crates\app\assets\app.ico"
!define MUI_UNICON "..\..\crates\app\assets\app.ico"
!define MUI_FINISHPAGE_RUN "$INSTDIR\${EXE_NAME}"
!define MUI_FINISHPAGE_RUN_TEXT "立即启动 ${APP_NAME}"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "SimpChinese"
!insertmacro MUI_LANGUAGE "English"

Section "${APP_NAME} 主程序（必需）" SecCore
  SectionIn RO

  ; Stop any running instance gracefully before overwriting binary.
  nsExec::ExecToLog 'taskkill /IM "${EXE_NAME}" /F'

  SetOutPath "$INSTDIR"
  File "/oname=${EXE_NAME}" "${EXE_PATH}"

  CreateDirectory "$SMPROGRAMS\${APP_NAME}"
  CreateShortCut "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk" "$INSTDIR\${EXE_NAME}"
  CreateShortCut "$SMPROGRAMS\${APP_NAME}\设置中心.lnk" "$INSTDIR\${EXE_NAME}" "--open-settings"
  CreateShortCut "$SMPROGRAMS\${APP_NAME}\卸载 ${APP_NAME}.lnk" "$INSTDIR\uninstall.exe"

  WriteUninstaller "$INSTDIR\uninstall.exe"

  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${APP_VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "Antigravity Usage Monitor"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
SectionEnd

Section "开机自动启动（当前用户）" SecAutostart
  WriteRegStr HKCU "${RUN_KEY}" "${RUN_VALUE}" '"$INSTDIR\${EXE_NAME}"'
SectionEnd

Section "Uninstall"
  ; Stop running instance first.
  nsExec::ExecToLog 'taskkill /IM "${EXE_NAME}" /F'

  ; Reversibly uninstall managed statusLine bridge & restore user's original settings.json.
  IfFileExists "$INSTDIR\${EXE_NAME}" 0 +2
    nsExec::ExecToLog '"$INSTDIR\${EXE_NAME}" --uninstall-bridge'

  ; Remove autostart registry value.
  DeleteRegValue HKCU "${RUN_KEY}" "${RUN_VALUE}"
  DeleteRegKey HKCU "${UNINSTALL_KEY}"

  ; Remove Start Menu shortcuts & installed files (preserves local ~/.gemini transcripts/ledger).
  Delete "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}\设置中心.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}\卸载 ${APP_NAME}.lnk"
  RMDir "$SMPROGRAMS\${APP_NAME}"

  Delete "$INSTDIR\${EXE_NAME}"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
SectionEnd
