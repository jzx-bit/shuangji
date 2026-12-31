Unicode true
Name "爽记"
OutFile "${PLAN_OUTPUT}"
InstallDir "$LOCALAPPDATA\Programs\plan"
InstallDirRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\jzx-bit.plan" "InstallLocation"
RequestExecutionLevel user
SetCompressor /SOLID lzma
VIProductVersion "${PLAN_VERSION}.0"
VIAddVersionKey "ProductName" "爽记"
VIAddVersionKey "FileDescription" "爽记安装程序"
VIAddVersionKey "FileVersion" "${PLAN_VERSION}"
VIAddVersionKey "LegalCopyright" "爽记贡献者"

!include "MUI2.nsh"
!define MUI_ICON "../assets/plan.ico"
!define MUI_UNICON "../assets/plan.ico"
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE English
!insertmacro MUI_LANGUAGE SimpChinese

Section "爽记"
    SetShellVarContext current
    SetOutPath "$INSTDIR"
    SetOverwrite try
    ClearErrors
    File /oname=plan.new.exe "${PLAN_BINARY}"
    IfErrors install_failed
    IfFileExists "$INSTDIR\plan.exe" 0 install_new
    ClearErrors
    Delete "$INSTDIR\plan.previous.exe"
    Rename "$INSTDIR\plan.exe" "$INSTDIR\plan.previous.exe"
    IfErrors install_failed

    install_new:
    ClearErrors
    Rename "$INSTDIR\plan.new.exe" "$INSTDIR\plan.exe"
    IfErrors restore_previous
    File /oname=LICENSE.txt "${PLAN_LICENSE}"
    IfErrors rollback_install
    File /oname=heading-OFL.txt "${PLAN_HEADING_LICENSE}"
    IfErrors rollback_install
    SetOutPath "$INSTDIR\fonts"
    File /oname=NotoSansCJKsc-Regular.otf "${PLAN_FONT}"
    IfErrors rollback_install
    File /oname=OFL.txt "${PLAN_FONT_LICENSE}"
    IfErrors rollback_install
    SetOutPath "$INSTDIR"
    WriteUninstaller "$INSTDIR\Uninstall.exe"
    IfErrors rollback_install
    Delete "$INSTDIR\plan.previous.exe"
    WriteRegStr HKCU "Software\Classes\AppUserModelId\io.github.jzxbit.plan" "DisplayName" "爽记"
    WriteRegStr HKCU "Software\Classes\AppUserModelId\io.github.jzxbit.plan" "IconUri" "$INSTDIR\plan.exe"
    CreateDirectory "$SMPROGRAMS\爽记"
    CreateShortCut "$SMPROGRAMS\爽记\爽记.lnk" "$INSTDIR\plan.exe"
    IfFileExists "$SMPROGRAMS\爽记\爽记.lnk" 0 keep_legacy
    Delete "$SMPROGRAMS\plan\plan.lnk"
    RMDir "$SMPROGRAMS\plan"
    keep_legacy:
    WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\jzx-bit.plan" "DisplayName" "爽记"
    WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\jzx-bit.plan" "DisplayVersion" "${PLAN_VERSION}"
    WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\jzx-bit.plan" "Publisher" "jzx-bit"
    WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\jzx-bit.plan" "InstallLocation" "$INSTDIR"
    WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\jzx-bit.plan" "DisplayIcon" "$INSTDIR\plan.exe"
    WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\jzx-bit.plan" "UninstallString" '$\"$INSTDIR\Uninstall.exe$\"'
    WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\jzx-bit.plan" "NoModify" 1
    WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\jzx-bit.plan" "NoRepair" 1
    Goto install_done

    rollback_install:
    Delete "$INSTDIR\plan.exe"
    restore_previous:
    IfFileExists "$INSTDIR\plan.previous.exe" 0 install_failed
    Rename "$INSTDIR\plan.previous.exe" "$INSTDIR\plan.exe"
    install_failed:
    Delete "$INSTDIR\plan.new.exe"
    SetErrorLevel 1
    MessageBox MB_ICONSTOP|MB_OK "Could not install 爽记. 在通知设置中关闭后台提醒，保存后退出爽记并重试。" /SD IDOK
    Abort
    install_done:
SectionEnd

Section "Uninstall"
    SetShellVarContext current
    IfFileExists "$INSTDIR\plan.exe" 0 remove_files
    ClearErrors
    Delete "$INSTDIR\plan.exe"
    IfErrors uninstall_failed

    remove_files:
    DeleteRegKey HKCU "Software\Classes\AppUserModelId\io.github.jzxbit.plan"
    Delete "$SMPROGRAMS\爽记\爽记.lnk"
    RMDir "$SMPROGRAMS\爽记"
    Delete "$SMPROGRAMS\plan\plan.lnk"
    RMDir "$SMPROGRAMS\plan"
    Delete "$INSTDIR\plan.new.exe"
    Delete "$INSTDIR\plan.previous.exe"
    Delete "$INSTDIR\LICENSE.txt"
    Delete "$INSTDIR\heading-OFL.txt"
    Delete "$INSTDIR\fonts\NotoSansCJKsc-Regular.otf"
    Delete "$INSTDIR\fonts\OFL.txt"
    RMDir "$INSTDIR\fonts"
    DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\jzx-bit.plan"
    Delete "$INSTDIR\Uninstall.exe"
    RMDir "$INSTDIR"
    Goto uninstall_done

    uninstall_failed:
    SetErrorLevel 1
    MessageBox MB_ICONSTOP|MB_OK "Could not uninstall 爽记. 在通知设置中关闭后台提醒，保存后退出爽记并重试。" /SD IDOK
    Abort
    uninstall_done:
SectionEnd
