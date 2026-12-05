!addplugindir "${IRIS_PLUGIN_DIR}"

; Remove only the pre-wizard CRC progress dialog from the generated PE stub.
; The archive CRC is still generated at build time and verified at launch.
!define IRIS_NSIS_STUB "${IRIS_PLUGIN_DIR}\iris-nsis-stub.exe"
!packhdr "${IRIS_NSIS_STUB}" 'pwsh.exe -NoProfile -File "${__FILEDIR__}\remove-verify-dialog.ps1" "${IRIS_NSIS_STUB}"'

; Reserve the plugin next to the web assets at the start of the solid archive.
ReserveFile /plugin IrisTheme.dll

Var IrisInstalledVersion
Var IrisThemeShortcutsActive
Var IrisThemeDesktopShortcut
Var IrisThemeStartShortcut
Var IrisMaintenanceHandle

!macro IrisThemeAssets function readyLabel
  Function ${function}
    InitPluginsDir
    IfFileExists "$PLUGINSDIR\iris-web\installer-runtime.html" ${readyLabel}
    Push $OUTDIR
    SetOutPath "$PLUGINSDIR\iris-web"
    File /r "${IRIS_WEB_DIR}\*"
    Pop $OUTDIR
    SetOutPath "$OUTDIR"
  ${readyLabel}:
  FunctionEnd
!macroend

!insertmacro IrisThemeAssets IrisEnsureWebAssets iris_installer_web_ready
!insertmacro IrisThemeAssets un.IrisEnsureWebAssets iris_uninstaller_web_ready

!macro IrisAttach page handle ensureFunction
  Call ${ensureFunction}
  IrisTheme::Attach /NOUNLOAD "$PLUGINSDIR\iris-web" "${page}" "$INSTDIR" "$IrisInstalledVersion" "${ESTIMATEDSIZE}" "${handle}"
!macroend

!macro IrisPageFunctions
  Function IrisWelcome
    !insertmacro IrisAttach "welcome" "0" "IrisEnsureWebAssets"
  FunctionEnd

  Function IrisMaintenance
    StrCpy $IrisMaintenanceHandle "0"
    ${If} $WixMode = 0
    ${AndIf} $R0 <> 0
      StrCpy $IrisMaintenanceHandle "$R3"
    ${EndIf}
    !insertmacro IrisAttach "maintenance" "$IrisMaintenanceHandle" "IrisEnsureWebAssets"
  FunctionEnd

  Function IrisDirectory
    !insertmacro IrisAttach "directory" "$mui.DirectoryPage.Directory" "IrisEnsureWebAssets"
  FunctionEnd

  Function IrisStartMenu
    !insertmacro IrisAttach "directory" "0" "IrisEnsureWebAssets"
  FunctionEnd

  Function IrisDirectoryLeave
    Call IrisReadShortcutChoices
  FunctionEnd

  Function IrisStartMenuLeave
    Call IrisReadShortcutChoices
  FunctionEnd

  Function IrisReadShortcutChoices
    IrisTheme::Shortcuts /NOUNLOAD
    Pop $IrisThemeDesktopShortcut
    Pop $IrisThemeStartShortcut
    StrCpy $IrisThemeShortcutsActive "0"
    StrCmp $IrisThemeDesktopShortcut "-1" iris_shortcuts_done
    StrCpy $IrisThemeShortcutsActive "1"
  iris_shortcuts_done:
  FunctionEnd

  Function IrisInstalling
    !insertmacro IrisAttach "installing" "0" "IrisEnsureWebAssets"
  FunctionEnd

  Function IrisCompleted
    !insertmacro IrisAttach "completed" "$mui.FinishPage.Run" "IrisEnsureWebAssets"
  FunctionEnd

  Function un.IrisUninstall
    !insertmacro IrisAttach "uninstall" "$DeleteAppDataCheckbox" "un.IrisEnsureWebAssets"
  FunctionEnd

  Function un.IrisInstalling
    !insertmacro IrisAttach "uninstalling" "0" "un.IrisEnsureWebAssets"
  FunctionEnd

  Function un.IrisFinishPre
    Call un.SkipIfPassive
    IrisTheme::Active /NOUNLOAD
    Pop $0
    StrCmp $0 "1" +2
    Abort
  FunctionEnd

  Function un.IrisFinishShow
    !insertmacro IrisAttach "uncompleted" "0" "un.IrisEnsureWebAssets"
  FunctionEnd
!macroend
