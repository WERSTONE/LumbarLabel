Target {{installer_target}}
Unicode {{unicode}}
ManifestDPIAware true
ManifestDPIAwareness PerMonitorV2

!if "{{compression}}" == "none"
  SetCompress off
!else
  SetCompressor /SOLID "{{compression}}"
!endif

!include LogicLib.nsh
!include FileFunc.nsh
!include x64.nsh
!include nsDialogs.nsh

{{#if tauri_dir}}
!define TAURIDIR "{{tauri_dir}}"
{{/if}}

!define MANUFACTURER "{{manufacturer}}"
!define PRODUCTNAME "{{product_name}}"
!define VERSION "{{version}}"
!define VERSIONWITHBUILD "{{version_with_build}}"
!define HOMEPAGE "{{homepage}}"
!define LICENSE "{{license}}"
!define INSTALLERICON "{{installer_icon}}"
!define MAINBINARYNAME "{{main_binary_name}}"
!define MAINBINARYSRCPATH "{{main_binary_path}}"
!define BUNDLEID "{{bundle_id}}"
!define COPYRIGHT "{{copyright}}"
!define OUTFILE "{{out_file}}"
!define ARCH "{{arch}}"
!define ESTIMATEDSIZE "{{estimated_size}}"
!define WINDOWSUNINSTKEY "Software\Microsoft\Windows\CurrentVersion\Uninstall"
!define UNINSTKEY "${WINDOWSUNINSTKEY}\${PRODUCTNAME}"
!define MANUKEY "Software\${MANUFACTURER}"
!define MANUPRODUCTKEY "${MANUKEY}\${PRODUCTNAME}"
!define WEBVIEW2APPGUID "{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"
!define THEMEDIR "${TAURIDIR}\nsis\theme\lumbarlabel-dark"

!addplugindir /x86-unicode "${TAURIDIR}\nsis\plugins\x86-unicode"

Name "${PRODUCTNAME}"
BrandingText "${COPYRIGHT}"
OutFile "${OUTFILE}"
ShowInstDetails nevershow
ShowUninstDetails nevershow
AutoCloseWindow true

!define PLACEHOLDER_INSTALL_DIR "placeholder\${PRODUCTNAME}"
InstallDir "${PLACEHOLDER_INSTALL_DIR}"

VIProductVersion "${VERSIONWITHBUILD}"
VIAddVersionKey "ProductName" "${PRODUCTNAME}"
VIAddVersionKey "FileDescription" "${PRODUCTNAME}"
VIAddVersionKey "LegalCopyright" "${COPYRIGHT}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"

RequestExecutionLevel user

!if "${INSTALLERICON}" != ""
  Icon "${INSTALLERICON}"
  UninstallIcon "${INSTALLERICON}"
!endif

Page instfiles

Var PluginResult
Var UiPercent
Var UiStatus
Var InstallError
Var DeleteConfigOption
Var DeleteConfigForced
Var RunningCheck

Function FormatDisplayPath
  ; Input/output in $0. Keep short paths unchanged; for long paths keep the
  ; drive prefix and leading folders plus the trailing folder name.
  StrLen $1 $0
  ${If} $1 <= 52
    Return
  ${EndIf}
  StrCpy $2 $0 3
  StrCpy $3 $0 14 3
  StrCpy $1 $0 26 -26
  StrCpy $0 "$2$3…$1"
FunctionEnd

Function .onInit
  SetShellVarContext current
  ${If} ${RunningX64}
    SetRegView 64
  ${EndIf}
  StrCpy $InstallError ""
  StrCpy $DeleteConfigOption "0"
  StrCpy $DeleteConfigForced "0"
  ${If} $INSTDIR == "${PLACEHOLDER_INSTALL_DIR}"
    StrCpy $INSTDIR "$LOCALAPPDATA\Programs\${PRODUCTNAME}"
  ${EndIf}
FunctionEnd

Function un.onInit
  SetShellVarContext current
  ${If} ${RunningX64}
    SetRegView 64
  ${EndIf}
  StrCpy $InstallError ""
  StrCpy $DeleteConfigOption "0"
  StrCpy $DeleteConfigForced "0"
  StrCpy $INSTDIR $EXEDIR
  ReadRegStr $0 HKCU "${UNINSTKEY}" "InstallLocation"
  ${If} $0 != ""
    StrCpy $INSTDIR $0
  ${EndIf}
  ${GetParameters} $R9
  ClearErrors
  ${GetOptions} $R9 "/DELETEAPPDATA" $R8
  ${IfNot} ${Errors}
    StrCpy $DeleteConfigOption "1"
    StrCpy $DeleteConfigForced "1"
  ${EndIf}
FunctionEnd

Function CheckAppRunning
  nsExec::ExecToStack 'cmd /c tasklist /FI "IMAGENAME eq ${MAINBINARYNAME}.exe" /NH | find /I "${MAINBINARYNAME}.exe" >nul'
  Pop $0
  Pop $1
  ${If} $0 == 0
    StrCpy $RunningCheck "1"
  ${Else}
    StrCpy $RunningCheck "0"
  ${EndIf}
FunctionEnd

Function EnsureWebView2
  ReadRegStr $0 HKLM "SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\${WEBVIEW2APPGUID}" "pv"
  ReadRegStr $1 HKCU "SOFTWARE\Microsoft\EdgeUpdate\Clients\${WEBVIEW2APPGUID}" "pv"
  ReadRegStr $2 HKLM "SOFTWARE\Microsoft\EdgeUpdate\Clients\${WEBVIEW2APPGUID}" "pv"
  ${If} $0 == ""
  ${AndIf} $1 == ""
  ${AndIf} $2 == ""
    Delete "$TEMP\MicrosoftEdgeWebview2Setup.exe"
    NSISdl::download "https://go.microsoft.com/fwlink/p/?LinkId=2124703" "$TEMP\MicrosoftEdgeWebview2Setup.exe"
    Pop $3
    ${If} $3 != "success"
      StrCpy $InstallError "无法下载 WebView2 运行库，请检查网络后重试。"
      Return
    ${EndIf}
    ExecWait '"$TEMP\MicrosoftEdgeWebview2Setup.exe" /silent /install' $4
    Delete "$TEMP\MicrosoftEdgeWebview2Setup.exe"
    ${If} $4 != 0
      StrCpy $InstallError "WebView2 运行库安装失败（错误码 $4）。"
      Return
    ${EndIf}
  ${EndIf}
FunctionEnd

Function PluginProgress
  nsis-duilib-ui::SetProgress "$UiPercent"
  Pop $PluginResult
  nsis-duilib-ui::SetStatus "$UiStatus"
  Pop $PluginResult
  Sleep 140
FunctionEnd

Function un.PluginProgress
  nsis-duilib-ui::SetProgress "$UiPercent"
  Pop $PluginResult
  nsis-duilib-ui::SetStatus "$UiStatus"
  Pop $PluginResult
  Sleep 140
FunctionEnd

Function InstallFiles
  ClearErrors
  SetOutPath "$INSTDIR"
  File "${MAINBINARYSRCPATH}"
  File /a "/oname=lumbarlabel-api.exe" "${TAURIDIR}\bin\lumbarlabel-api.exe"
  File /a "/oname=lumbarlabel-mcp.exe" "${TAURIDIR}\bin\lumbarlabel-mcp.exe"
  IfErrors install_files_failed
  ${IfNot} ${FileExists} "$INSTDIR\${MAINBINARYNAME}.exe"
    Goto install_files_failed
  ${EndIf}
  ${IfNot} ${FileExists} "$INSTDIR\lumbarlabel-api.exe"
    Goto install_files_failed
  ${EndIf}
  ${IfNot} ${FileExists} "$INSTDIR\lumbarlabel-mcp.exe"
    Goto install_files_failed
  ${EndIf}
  Return
install_files_failed:
  StrCpy $InstallError "复制应用程序文件失败，请检查磁盘空间与目录权限后重试。"
FunctionEnd

Function InstallShortcutsAndRegistry
  ClearErrors
  CreateShortCut "$SMPROGRAMS\${PRODUCTNAME}.lnk" "$INSTDIR\${MAINBINARYNAME}.exe"
  CreateShortCut "$DESKTOP\${PRODUCTNAME}.lnk" "$INSTDIR\${MAINBINARYNAME}.exe"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  IfErrors install_links_failed
  ${IfNot} ${FileExists} "$INSTDIR\${MAINBINARYNAME}.exe"
    Goto install_links_failed
  ${EndIf}
  ${IfNot} ${FileExists} "$INSTDIR\uninstall.exe"
    Goto install_links_failed
  ${EndIf}
  ClearErrors
  WriteRegStr HKCU "${MANUPRODUCTKEY}" "" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTKEY}" "MainBinaryName" "${MAINBINARYNAME}.exe"
  WriteRegStr HKCU "${UNINSTKEY}" "DisplayName" "${PRODUCTNAME}"
  WriteRegStr HKCU "${UNINSTKEY}" "DisplayIcon" "$\"$INSTDIR\${MAINBINARYNAME}.exe$\""
  WriteRegStr HKCU "${UNINSTKEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTKEY}" "Publisher" "${MANUFACTURER}"
  WriteRegStr HKCU "${UNINSTKEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTKEY}" "UninstallString" "$\"$INSTDIR\uninstall.exe$\""
  WriteRegStr HKCU "${UNINSTKEY}" "QuietUninstallString" "$\"$INSTDIR\uninstall.exe$\" /S"
  WriteRegDWORD HKCU "${UNINSTKEY}" "NoModify" "1"
  WriteRegDWORD HKCU "${UNINSTKEY}" "NoRepair" "1"
  WriteRegDWORD HKCU "${UNINSTKEY}" "EstimatedSize" "${ESTIMATEDSIZE}"
  !if "${HOMEPAGE}" != ""
    WriteRegStr HKCU "${UNINSTKEY}" "URLInfoAbout" "${HOMEPAGE}"
    WriteRegStr HKCU "${UNINSTKEY}" "URLUpdateInfo" "${HOMEPAGE}"
    WriteRegStr HKCU "${UNINSTKEY}" "HelpLink" "${HOMEPAGE}"
  !endif
  IfErrors install_reg_failed
  Return
install_links_failed:
  StrCpy $InstallError "创建快捷方式或卸载程序失败，请检查安装目录权限后重试。"
  Return
install_reg_failed:
  StrCpy $InstallError "写入卸载注册表信息失败，请检查账户权限后重试。"
FunctionEnd

Function InstallPayload
  StrCpy $InstallError ""
  Call InstallFiles
  ${If} $InstallError != ""
    Return
  ${EndIf}
  Call InstallShortcutsAndRegistry
FunctionEnd

Function SilentInstall
  StrCpy $InstallError ""
  Call CheckAppRunning
  ${If} $RunningCheck == "1"
    SetErrorLevel 3
    Return
  ${EndIf}
  Call EnsureWebView2
  ${If} $InstallError != ""
    SetErrorLevel 2
    Return
  ${EndIf}
  Call InstallPayload
  ${If} $InstallError != ""
    SetErrorLevel 2
    Return
  ${EndIf}
FunctionEnd

Function ModernInstall
  StrCpy $InstallError ""
  InitPluginsDir
  SetOutPath "$PLUGINSDIR\theme"
  File /r "${THEMEDIR}\*.*"

  nsis-duilib-ui::Init "$PLUGINSDIR\theme" "zh-CN" "${VERSION}"
  Pop $PluginResult
  StrCmp $PluginResult "ok" 0 modern_fallback
  nsis-duilib-ui::SetPage "welcome"
  Pop $PluginResult
  StrCmp $PluginResult "ok" 0 modern_fallback
  nsis-duilib-ui::SetVersion "${VERSION}"
  Pop $PluginResult
  StrCmp $PluginResult "ok" 0 modern_fallback
  StrCpy $0 "$INSTDIR"
  Call FormatDisplayPath
  nsis-duilib-ui::SetInstallDirectory "$0"
  Pop $PluginResult
  StrCmp $PluginResult "ok" 0 modern_fallback
  nsis-duilib-ui::Show
  Pop $PluginResult
  StrCmp $PluginResult "ok" 0 modern_fallback
  ShowWindow $HWNDPARENT ${SW_HIDE}

welcome_loop:
  nsis-duilib-ui::WaitForEvent
  Pop $PluginResult
  ${If} $PluginResult == "primary"
  ${OrIf} $PluginResult == "primary-current"
  ${OrIf} $PluginResult == "primary-all"
    Goto modern_start
  ${ElseIf} $PluginResult == "browse"
  ${OrIf} $PluginResult == "browse-current"
  ${OrIf} $PluginResult == "browse-all"
    Goto modern_browse
  ${ElseIf} $PluginResult == "cancel"
  ${OrIf} $PluginResult == "closed"
    Goto modern_cancel
  ${ElseIf} $PluginResult == "none"
    Goto welcome_loop
  ${EndIf}
  Goto welcome_loop

modern_browse:
  nsDialogs::SelectFolderDialog "选择 LumbarLabel 安装位置" "$INSTDIR"
  Pop $0
  StrCmp $0 "" welcome_loop
  StrCpy $INSTDIR "$0"
  StrCpy $0 "$INSTDIR"
  Call FormatDisplayPath
  nsis-duilib-ui::SetInstallDirectory "$0"
  Pop $PluginResult
  StrCmp $PluginResult "ok" welcome_loop modern_cancel

modern_start:
  Call CheckAppRunning
  ${If} $RunningCheck == "1"
    MessageBox MB_OK|MB_ICONEXCLAMATION "检测到 LumbarLabel 正在运行，请先关闭应用后再试。"
    Goto welcome_loop
  ${EndIf}
  StrCpy $InstallError ""
  nsis-duilib-ui::SetPage "installing"
  Pop $PluginResult
  StrCmp $PluginResult "ok" 0 modern_cancel
  StrCpy $UiPercent "8"
  StrCpy $UiStatus "正在检查 WebView2 运行库…"
  Call PluginProgress

  Call EnsureWebView2
  ${If} $InstallError != ""
    Goto modern_error_show
  ${EndIf}

  StrCpy $UiPercent "35"
  StrCpy $UiStatus "正在复制应用程序文件…"
  Call PluginProgress
  Call InstallFiles
  ${If} $InstallError != ""
    Goto modern_error_show
  ${EndIf}

  StrCpy $UiPercent "80"
  StrCpy $UiStatus "正在创建快捷方式与卸载程序…"
  Call PluginProgress
  Call InstallShortcutsAndRegistry
  ${If} $InstallError != ""
    Goto modern_error_show
  ${EndIf}

  StrCpy $UiPercent "92"
  StrCpy $UiStatus "正在完成安装…"
  Call PluginProgress
  StrCpy $UiPercent "100"
  StrCpy $UiStatus "安装完成"
  Call PluginProgress

  StrCpy $0 "$INSTDIR"
  Call FormatDisplayPath
  nsis-duilib-ui::SetInstallDirectory "$0"
  Pop $PluginResult
  nsis-duilib-ui::SetPage "finish"
  Pop $PluginResult
  StrCmp $PluginResult "ok" 0 modern_cancel
  Goto finish_loop

finish_loop:
  nsis-duilib-ui::WaitForEvent
  Pop $PluginResult
  ${If} $PluginResult == "primary"
  ${OrIf} $PluginResult == "primary-current"
  ${OrIf} $PluginResult == "primary-all"
    Goto modern_launch
  ${ElseIf} $PluginResult == "cancel"
  ${OrIf} $PluginResult == "closed"
    Goto modern_finish_close
  ${ElseIf} $PluginResult == "none"
    Goto finish_loop
  ${EndIf}
  Goto finish_loop

modern_launch:
  nsis-duilib-ui::GetCheckboxState "chkShortcut"
  Pop $0
  ${If} $0 == "1"
    CreateShortCut "$DESKTOP\${PRODUCTNAME}.lnk" "$INSTDIR\${MAINBINARYNAME}.exe"
  ${Else}
    Delete "$DESKTOP\${PRODUCTNAME}.lnk"
  ${EndIf}
  nsis-duilib-ui::GetCheckboxState "chkRun"
  Pop $0
  ${If} $0 == "1"
    ExecShell "open" "$\"$INSTDIR\${MAINBINARYNAME}.exe$\""
  ${EndIf}
  Goto modern_done

modern_finish_close:
  nsis-duilib-ui::GetCheckboxState "chkShortcut"
  Pop $0
  ${If} $0 == "1"
    CreateShortCut "$DESKTOP\${PRODUCTNAME}.lnk" "$INSTDIR\${MAINBINARYNAME}.exe"
  ${Else}
    Delete "$DESKTOP\${PRODUCTNAME}.lnk"
  ${EndIf}
  nsis-duilib-ui::GetCheckboxState "chkRun"
  Pop $0
  Goto modern_done

modern_error_show:
  nsis-duilib-ui::SetPage "error"
  Pop $PluginResult
  StrCmp $PluginResult "ok" 0 modern_cancel
  nsis-duilib-ui::SetStatus "$InstallError"
  Pop $PluginResult
  Goto modern_error_loop

modern_error_loop:
  nsis-duilib-ui::WaitForEvent
  Pop $PluginResult
  ${If} $PluginResult == "primary"
  ${OrIf} $PluginResult == "primary-current"
  ${OrIf} $PluginResult == "primary-all"
    Goto modern_retry
  ${ElseIf} $PluginResult == "cancel"
  ${OrIf} $PluginResult == "closed"
    Goto modern_cancel
  ${ElseIf} $PluginResult == "none"
    Goto modern_error_loop
  ${EndIf}
  Goto modern_error_loop

modern_retry:
  Goto modern_start

modern_done:
  nsis-duilib-ui::Shutdown
  Pop $PluginResult
  Quit

modern_cancel:
  nsis-duilib-ui::Shutdown
  Pop $PluginResult
  Quit

modern_fallback:
  nsis-duilib-ui::Shutdown
  Pop $PluginResult
  ShowWindow $HWNDPARENT ${SW_SHOW}
  Call SilentInstall
  ${If} $InstallError != ""
    MessageBox MB_OK|MB_ICONSTOP "$InstallError"
  ${EndIf}
FunctionEnd

Function un.RemoveProgramFiles
  ClearErrors
  Delete "$INSTDIR\${MAINBINARYNAME}.exe"
  Delete "$INSTDIR\lumbarlabel-api.exe"
  Delete "$INSTDIR\lumbarlabel-mcp.exe"
  Delete "$INSTDIR\uninstall.exe"
  ${If} ${FileExists} "$INSTDIR\${MAINBINARYNAME}.exe"
    Goto un_remove_files_failed
  ${EndIf}
  ${If} ${FileExists} "$INSTDIR\lumbarlabel-api.exe"
    Goto un_remove_files_failed
  ${EndIf}
  ${If} ${FileExists} "$INSTDIR\lumbarlabel-mcp.exe"
    Goto un_remove_files_failed
  ${EndIf}
  Return
un_remove_files_failed:
  StrCpy $InstallError "无法移除应用程序文件，请关闭正在运行的程序后重试。"
FunctionEnd

Function un.RemoveShortcutsAndRegistry
  Delete "$SMPROGRAMS\${PRODUCTNAME}.lnk"
  Delete "$DESKTOP\${PRODUCTNAME}.lnk"
  DeleteRegKey HKCU "${UNINSTKEY}"
  DeleteRegKey HKCU "${MANUPRODUCTKEY}"
  DeleteRegKey /ifempty HKCU "${MANUKEY}"
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "${PRODUCTNAME}"
FunctionEnd

Function un.RemoveConfig
  RmDir /r "$APPDATA\${PRODUCTNAME}"
  RmDir /r "$APPDATA\${BUNDLEID}"
  RmDir /r "$LOCALAPPDATA\${BUNDLEID}"
FunctionEnd

Function un.RemovePayload
  StrCpy $InstallError ""
  Call un.RemoveProgramFiles
  ${If} $InstallError != ""
    Return
  ${EndIf}
  Call un.RemoveShortcutsAndRegistry
  ${If} $DeleteConfigOption == "1"
    Call un.RemoveConfig
  ${EndIf}
  RMDir "$INSTDIR"
FunctionEnd

Function un.SilentUninstall
  StrCpy $InstallError ""
  Call un.CheckRunningForUninstall
  ${If} $RunningCheck == "1"
    SetErrorLevel 3
    Return
  ${EndIf}
  Call un.RemovePayload
  ${If} $InstallError != ""
    SetErrorLevel 2
    Return
  ${EndIf}
FunctionEnd

Function un.ModernUninstall
  StrCpy $InstallError ""
  InitPluginsDir
  SetOutPath "$PLUGINSDIR\theme"
  File /r "${THEMEDIR}\*.*"

  nsis-duilib-ui::Init "$PLUGINSDIR\theme" "zh-CN" "${VERSION}"
  Pop $PluginResult
  StrCmp $PluginResult "ok" 0 un_fallback
  nsis-duilib-ui::SetPage "uninstallWelcome"
  Pop $PluginResult
  StrCmp $PluginResult "ok" 0 un_fallback
  nsis-duilib-ui::SetVersion "${VERSION}"
  Pop $PluginResult
  StrCmp $PluginResult "ok" 0 un_fallback
  nsis-duilib-ui::Show
  Pop $PluginResult
  StrCmp $PluginResult "ok" 0 un_fallback
  ShowWindow $HWNDPARENT ${SW_HIDE}

un_welcome_loop:
  nsis-duilib-ui::WaitForEvent
  Pop $PluginResult
  ${If} $PluginResult == "primary"
  ${OrIf} $PluginResult == "primary-current"
  ${OrIf} $PluginResult == "primary-all"
    Goto un_start
  ${ElseIf} $PluginResult == "cancel"
  ${OrIf} $PluginResult == "closed"
    Goto un_cancel
  ${ElseIf} $PluginResult == "none"
    Goto un_welcome_loop
  ${EndIf}
  Goto un_welcome_loop

un_start:
  Call un.CheckRunningForUninstall
  ${If} $RunningCheck == "1"
    MessageBox MB_OK|MB_ICONEXCLAMATION "检测到 LumbarLabel 正在运行，请先关闭应用后再卸载。"
    Goto un_welcome_loop
  ${EndIf}
  ${If} $DeleteConfigForced != "1"
    nsis-duilib-ui::GetCheckboxState "chkDeleteConfig"
    Pop $0
    ${If} $0 == "1"
      StrCpy $DeleteConfigOption "1"
    ${Else}
      StrCpy $DeleteConfigOption "0"
    ${EndIf}
  ${EndIf}

un_begin:
  StrCpy $InstallError ""
  nsis-duilib-ui::SetPage "uninstalling"
  Pop $PluginResult
  StrCmp $PluginResult "ok" 0 un_cancel
  StrCpy $UiPercent "15"
  StrCpy $UiStatus "正在移除应用文件…"
  Call un.PluginProgress
  Call un.RemoveProgramFiles
  ${If} $InstallError != ""
    Goto un_show_error
  ${EndIf}
  StrCpy $UiPercent "75"
  StrCpy $UiStatus "正在清理快捷方式与注册表…"
  Call un.PluginProgress
  Call un.RemoveShortcutsAndRegistry
  ${If} $DeleteConfigOption == "1"
    StrCpy $UiPercent "95"
    StrCpy $UiStatus "正在清理应用配置…"
    Call un.PluginProgress
    Call un.RemoveConfig
  ${EndIf}
  RMDir "$INSTDIR"
  StrCpy $UiPercent "100"
  StrCpy $UiStatus "卸载完成"
  Call un.PluginProgress
  ${If} $DeleteConfigOption == "1"
    StrCpy $UiStatus "程序已移除，用户配置与 API Key 已删除。"
  ${Else}
    StrCpy $UiStatus "程序已移除，用户配置与 API Key 已保留。"
  ${EndIf}
  nsis-duilib-ui::SetStatus "$UiStatus"
  Pop $PluginResult
  nsis-duilib-ui::SetPage "uninstallFinish"
  Pop $PluginResult
  StrCmp $PluginResult "ok" 0 un_cancel
  nsis-duilib-ui::SetStatus "$UiStatus"
  Pop $PluginResult
  Goto un_finish_loop

un_finish_loop:
  nsis-duilib-ui::WaitForEvent
  Pop $PluginResult
  ${If} $PluginResult == "primary"
  ${OrIf} $PluginResult == "primary-current"
  ${OrIf} $PluginResult == "primary-all"
    Goto un_done
  ${ElseIf} $PluginResult == "cancel"
  ${OrIf} $PluginResult == "closed"
    Goto un_done
  ${ElseIf} $PluginResult == "none"
    Goto un_finish_loop
  ${EndIf}
  Goto un_finish_loop

un_show_error:
  nsis-duilib-ui::SetPage "uninstallError"
  Pop $PluginResult
  StrCmp $PluginResult "ok" 0 un_cancel
  nsis-duilib-ui::SetStatus "$InstallError"
  Pop $PluginResult
  Goto un_error_loop

un_error_loop:
  nsis-duilib-ui::WaitForEvent
  Pop $PluginResult
  ${If} $PluginResult == "primary"
  ${OrIf} $PluginResult == "primary-current"
  ${OrIf} $PluginResult == "primary-all"
    Goto un_retry
  ${ElseIf} $PluginResult == "cancel"
  ${OrIf} $PluginResult == "closed"
    Goto un_cancel
  ${ElseIf} $PluginResult == "none"
    Goto un_error_loop
  ${EndIf}
  Goto un_error_loop

un_retry:
  StrCpy $InstallError ""
  Call un.RemovePayload
  ${If} $InstallError != ""
    Goto un_show_error
  ${EndIf}
  ${If} $DeleteConfigOption == "1"
    StrCpy $UiStatus "程序已移除，用户配置与 API Key 已删除。"
  ${Else}
    StrCpy $UiStatus "程序已移除，用户配置与 API Key 已保留。"
  ${EndIf}
  nsis-duilib-ui::SetPage "uninstallFinish"
  Pop $PluginResult
  StrCmp $PluginResult "ok" 0 un_cancel
  nsis-duilib-ui::SetStatus "$UiStatus"
  Pop $PluginResult
  Goto un_finish_loop

un_done:
  nsis-duilib-ui::Shutdown
  Pop $PluginResult
  Quit

un_cancel:
  nsis-duilib-ui::Shutdown
  Pop $PluginResult
  Quit

un_fallback:
  nsis-duilib-ui::Shutdown
  Pop $PluginResult
  ShowWindow $HWNDPARENT ${SW_SHOW}
  Call un.SilentUninstall
  ${If} $InstallError != ""
    MessageBox MB_OK|MB_ICONSTOP "$InstallError"
  ${EndIf}
FunctionEnd

Function un.CheckRunningForUninstall
  nsExec::ExecToStack 'cmd /c tasklist /FI "IMAGENAME eq ${MAINBINARYNAME}.exe" /NH | find /I "${MAINBINARYNAME}.exe" >nul'
  Pop $0
  Pop $1
  ${If} $0 == 0
    StrCpy $RunningCheck "1"
  ${Else}
    StrCpy $RunningCheck "0"
  ${EndIf}
FunctionEnd

Section "Install" SecInstall
  IfSilent silent_install
  Call ModernInstall
  Goto install_done
silent_install:
  Call SilentInstall
install_done:
SectionEnd

Section "Uninstall"
  IfSilent silent_uninstall
  Call un.ModernUninstall
  Goto uninstall_done
silent_uninstall:
  Call un.SilentUninstall
uninstall_done:
SectionEnd
