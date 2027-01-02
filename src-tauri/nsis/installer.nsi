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
!include WinVer.nsh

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

!include LogicLib.nsh

Page instfiles

Var ModernUiActive
Var PluginResult
Var UiPercent
Var UiStatus
Var InstallError
Var DeleteConfigOption
Var RunningCheck

Function .onInit
  SetShellVarContext current
  ${If} ${RunningX64}
    SetRegView 64
  ${EndIf}
  StrCpy $ModernUiActive "0"
  StrCpy $InstallError ""
  StrCpy $DeleteConfigOption "0"
  ${If} $INSTDIR == "${PLACEHOLDER_INSTALL_DIR}"
    StrCpy $INSTDIR "$LOCALAPPDATA\Programs\${PRODUCTNAME}"
  ${EndIf}
FunctionEnd

Function un.onInit
  SetShellVarContext current
  ${If} ${RunningX64}
    SetRegView 64
  ${EndIf}
  StrCpy $ModernUiActive "0"
  StrCpy $InstallError ""
  StrCpy $DeleteConfigOption "0"
  StrCpy $INSTDIR $EXEDIR
  ReadRegStr $0 HKCU "${UNINSTKEY}" "InstallLocation"
  ${If} $0 != ""
    StrCpy $INSTDIR $0
  ${EndIf}
  ${GetParameters} $R9
  ${GetOptions} $R9 "/DELETEAPPDATA" $R8
  ${IfNot} ${Errors}
    StrCpy $DeleteConfigOption "1"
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

Function InstallPayload
  SetOutPath "$INSTDIR"
  File "${MAINBINARYSRCPATH}"
  File /a "/oname=lumbarlabel-api.exe" "${TAURIDIR}\bin\lumbarlabel-api.exe"
  File /a "/oname=lumbarlabel-mcp.exe" "${TAURIDIR}\bin\lumbarlabel-mcp.exe"

  CreateShortCut "$SMPROGRAMS\${PRODUCTNAME}.lnk" "$INSTDIR\${MAINBINARYNAME}.exe"
  WriteUninstaller "$INSTDIR\uninstall.exe"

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
  WriteRegDWORD HKCU "${UNINSTKEY}" "EstimatedSize" "36000"
  !if "${HOMEPAGE}" != ""
    WriteRegStr HKCU "${UNINSTKEY}" "URLInfoAbout" "${HOMEPAGE}"
    WriteRegStr HKCU "${UNINSTKEY}" "URLUpdateInfo" "${HOMEPAGE}"
    WriteRegStr HKCU "${UNINSTKEY}" "HelpLink" "${HOMEPAGE}"
  !endif
FunctionEnd

Function SilentInstall
  Call EnsureWebView2
  ${If} $InstallError != ""
    MessageBox MB_OK|MB_ICONSTOP "$InstallError"
    SetErrorLevel 2
    Abort
  ${EndIf}
  Call InstallPayload
FunctionEnd

Function ModernInstall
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
  nsis-duilib-ui::SetInstallDirectory "$INSTDIR"
  Pop $PluginResult
  StrCmp $PluginResult "ok" 0 modern_fallback
  nsis-duilib-ui::Show
  Pop $PluginResult
  StrCmp $PluginResult "ok" 0 modern_fallback
  StrCpy $ModernUiActive "1"
  ShowWindow $HWNDPARENT ${SW_HIDE}

welcome_loop:
  nsis-duilib-ui::WaitForEvent
  Pop $PluginResult
  StrCmp $PluginResult "primary" modern_start
  StrCmp $PluginResult "primary-current" modern_start
  StrCmp $PluginResult "primary-all" modern_start
  StrCmp $PluginResult "browse" modern_browse
  StrCmp $PluginResult "browse-current" modern_browse
  StrCmp $PluginResult "browse-all" modern_browse
  Goto modern_cancel

modern_browse:
  nsDialogs::SelectFolderDialog "选择 LumbarLabel 安装位置" "$INSTDIR"
  Pop $0
  StrCmp $0 "" welcome_loop
  StrCpy $INSTDIR "$0"
  nsis-duilib-ui::SetInstallDirectory "$INSTDIR"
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
  StrCpy $UiStatus "正在准备安装..."
  Call PluginProgress

  Call EnsureWebView2
  ${If} $InstallError != ""
    nsis-duilib-ui::SetStatus "$InstallError"
    Pop $PluginResult
    nsis-duilib-ui::SetPage "error"
    Pop $PluginResult
    StrCmp $PluginResult "ok" 0 modern_cancel
    nsis-duilib-ui::WaitForEvent
    Pop $PluginResult
    StrCmp $PluginResult "primary" modern_retry
    StrCmp $PluginResult "primary-current" modern_retry
    StrCmp $PluginResult "primary-all" modern_retry
    Goto modern_cancel
  ${EndIf}

  StrCpy $UiPercent "35"
  StrCpy $UiStatus "正在复制应用程序文件..."
  Call PluginProgress
  Call InstallPayload
  StrCpy $UiPercent "92"
  StrCpy $UiStatus "正在完成安装..."
  Call PluginProgress

  nsis-duilib-ui::SetPage "finish"
  Pop $PluginResult
  StrCmp $PluginResult "ok" 0 modern_cancel
  nsis-duilib-ui::WaitForEvent
  Pop $PluginResult
  StrCmp $PluginResult "primary" modern_launch
  Goto modern_done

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

modern_retry:
  StrCpy $InstallError ""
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
FunctionEnd

Function un.RemovePayload
  Delete "$INSTDIR\${MAINBINARYNAME}.exe"
  Delete "$INSTDIR\lumbarlabel-api.exe"
  Delete "$INSTDIR\lumbarlabel-mcp.exe"
  Delete "$INSTDIR\uninstall.exe"
  Delete "$SMPROGRAMS\${PRODUCTNAME}.lnk"
  Delete "$DESKTOP\${PRODUCTNAME}.lnk"
  DeleteRegKey HKCU "${UNINSTKEY}"
  DeleteRegKey HKCU "${MANUPRODUCTKEY}"
  DeleteRegKey /ifempty HKCU "${MANUKEY}"
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "${PRODUCTNAME}"
  ${If} $DeleteConfigOption == "1"
    RmDir /r "$APPDATA\${PRODUCTNAME}"
    RmDir /r "$APPDATA\${BUNDLEID}"
    RmDir /r "$LOCALAPPDATA\${BUNDLEID}"
  ${EndIf}
  RMDir "$INSTDIR"
FunctionEnd

Function un.SilentUninstall
  Call un.RemovePayload
FunctionEnd

Function un.ModernUninstall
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
  StrCpy $ModernUiActive "1"
  ShowWindow $HWNDPARENT ${SW_HIDE}

un_welcome_loop:
  nsis-duilib-ui::WaitForEvent
  Pop $PluginResult
  StrCmp $PluginResult "primary" un_start
  StrCmp $PluginResult "primary-current" un_start
  StrCmp $PluginResult "primary-all" un_start
  Goto un_cancel

un_start:
  Call un.CheckRunningForUninstall
  ${If} $RunningCheck == "1"
    MessageBox MB_OK|MB_ICONEXCLAMATION "检测到 LumbarLabel 正在运行，请先关闭应用后再卸载。"
    Goto un_welcome_loop
  ${EndIf}
  nsis-duilib-ui::GetCheckboxState "chkDeleteConfig"
  Pop $0
  ${If} $0 == "1"
    StrCpy $DeleteConfigOption "1"
  ${Else}
    StrCpy $DeleteConfigOption "0"
  ${EndIf}

un_begin:
  nsis-duilib-ui::SetPage "uninstalling"
  Pop $PluginResult
  StrCmp $PluginResult "ok" 0 un_cancel
  StrCpy $UiPercent "15"
  StrCpy $UiStatus "正在移除应用文件..."
  Call un.PluginProgress
  Call un.RemovePayload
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
  nsis-duilib-ui::WaitForEvent
  Pop $PluginResult
  Goto un_done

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
