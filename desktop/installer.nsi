; FreeHand Windows 安装包（NSIS 3.x / Unicode）。
;
; 这是 Electron 打包流程的离线安装器脚本（替代官方 NSIS 在线下载模板）：
; 本机 NSIS 3.x 直接编译 stage\electron（Electron 壳 + Rust 运行时 + web 页面），产出
; <产品名>_<版本>_x64-setup.exe。由 desktop/scripts/package-exe.ps1 调用。
;
; **安装范围（需求方 2026-12-15）：必须管理员运行，全机器安装**：
;   * manifest 请求 requireAdministrator（UAC 提示），没有管理员权限无法安装；
;   * 程序装到 %ProgramFiles%\FreeHand-rs（不是 %LOCALAPPDATA%）；
;   * 卸载信息写 HKLM（64 位视图），开始菜单/桌面快捷方式写到所有用户（SetShellVarContext all）；
;   * 用户数据仍按用户隔离：桌面端 `serviceHome()` 把 `.freehand-home` 放在
;     `%LOCALAPPDATA%\FreeHand-rs\.freehand-home`（见 desktop/src/main.ts），
;     卸载**不删除**它，只清 Electron 缓存、已下载的 updates 目录与 shell 日志。
;
; 2026-12-04 曾拍板"每用户安装、不要 UAC"（台账 159），2026-12-15 需求方改为管理员运行（台账 235），
; 本脚本保留升端口径：静默安装先清掉旧的每用户安装（`%LOCALAPPDATA%\FreeHand`）再装到 Program Files；
; 图形界面的旧安装会先询问"卸载旧版本/覆盖安装"。
;
; 由 package-exe.ps1 调用，参数全部用 /D 传入（不要在脚本里写死版本）：
;   makensis /Dsrcdir=<target\release> /Doutfile=<...setup.exe> /Dversion=0.1.1 \
;            /Dvier=0.1.1.0 /Dicon=<icon.ico> installer.nsi

Unicode true
!include "MUI2.nsh"
!include "FileFunc.nsh"
!include "LogicLib.nsh"

!ifndef srcdir
  !define srcdir "."
!endif
!ifndef outfile
  !define outfile "FreeHand-setup.exe"
!endif
!ifndef version
  !define version "0.0.0"
!endif
!ifndef vier
  !define vier "0.0.0.0"
!endif
!ifndef icon
  !define icon ""
!endif

!define APPNAME "FreeHand-rs"
!define UNKEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\FreeHand-rs"
; 旧品牌（0.1.5.28 及之前）的名字：升级时先清掉旧安装，避免机器上同时存在两份。
!define OLD_APPNAME "FreeHand"
!define OLD_UNKEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\FreeHand"

Name "${APPNAME} ${version}"
OutFile "${outfile}"
; 64 位程序（Electron x64）：装到真正的 Program Files，注册表用 64 位视图，
; 这样"应用和功能"里不会出现 WOW6432Node 下的一份影子条目。
InstallDir "$PROGRAMFILES64\${APPNAME}"
InstallDirRegKey HKLM "${UNKEY}" "InstallLocation"
; 需求方 2026-12-15：安装包必须管理员运行（全机器安装）。`admin` = requireAdministrator，
; 没有管理员权限时安装器不会启动，不会出现"装了一半"的每用户残留。
RequestExecutionLevel admin
; `SetCompressor /FINAL lzma` compresses the payload *solid*, so the installer decompresses all of it into one
; contiguous mapping before copying a single file. On a locked-down host that mapping is refused and the installer
; dies with "Error writing temporary file. Make sure your temp folder is valid." before it installs anything — the
; message points at %TEMP%, which is a red herring. `/SOLID lzma` is what keeps that behaviour; plain `lzma` and
; `zlib` stream entry by entry and install fine. Default is `zlib` (34.5% of the raw payload against 24.0% for
; solid lzma, i.e. ~3.2 MB larger) because a package that silently refuses to install is worse than a bigger one;
; `/Dsolid` opts back into the smaller solid build for hosts that accept the mapping.
!ifdef solid
  SetCompressor /FINAL lzma
!else
  SetCompressor /FINAL zlib
!endif
BrandingText "${APPNAME} ${version}"

VIProductVersion "${vier}"
VIAddVersionKey "ProductName" "${APPNAME}"
VIAddVersionKey "ProductVersion" "${version}"
VIAddVersionKey "FileDescription" "${APPNAME} installer"
VIAddVersionKey "FileVersion" "${version}"
VIAddVersionKey "LegalCopyright" "Copyright (c) FreeHand-rs contributors"

!if "${icon}" != ""
  Icon "${icon}"
  UninstallIcon "${icon}"
!endif

!define MUI_ABORTWARNING
; 完成页“运行 FreeHand-rs”复选框（默认勾选）。安装器是提权的，直接 Exec 会让壳以管理员身份运行，而 Electron
; 的数据目录/渲染进程对提权宿主不友好（2026-12-15 实测报“无法创建数据目录”）；所以通过已登录用户的 explorer.exe
; 转交启动，拿到普通（medium）令牌（`LaunchFreeHandRs`）。
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_FUNCTION "LaunchFreeHandRs"
!define MUI_FINISHPAGE_RUN_TEXT "运行 FreeHand-rs (Run FreeHand-rs)"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "SimpChinese"
!insertmacro MUI_LANGUAGE "English"

; 完成页“运行 FreeHand-rs”：经 explorer 以普通用户身份启动；explorer 失败时退回直接启动。
Function LaunchFreeHandRs
  Exec '"$WINDIR\explorer.exe" "$INSTDIR\freehand-desktop.exe"'
  IfErrors 0 done
  Exec '"$INSTDIR\freehand-desktop.exe"'
  done:
FunctionEnd

; 静默升级（自动更新传 /S）不显示完成页，MUI_FINISHPAGE_RUN 的“运行 FreeHand-rs”不会执行；
; 装入后用 explorer 以登录用户（非提权）身份重新打开应用，更新完成即可直接继续使用。
Function .onInstSuccess
  IfSilent relaunch done
relaunch:
  Call LaunchFreeHandRs
done:
FunctionEnd

; Upgrade handling. Plain `IfFileExists`/`IfSilent`/`Goto`, deliberately **not** LogicLib: `${If} ${Silent}` expands
; to LogicLib's own labels and block bookkeeping, so a `Goto` out of the block leaves that bookkeeping inconsistent
; and the silent path then does nothing at all - the installer exits 0 without copying a file. This is the shape
; NSIS itself recommends for a jump-based flow.
; End only the processes whose executable lives under DIR (F62), never global /IM matches.
!macro KillProcessesUnder DIR
  ; The `\*` pattern keeps `Foo` from matching a sibling `Foo-old` (and an exe that happens to share the prefix);
  ; PowerShell `-like` is case-insensitive.
  nsExec::ExecToLog 'powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "Get-CimInstance Win32_Process -ErrorAction SilentlyContinue | Where-Object { $$_.ExecutablePath -ne $$null -and $$_.ExecutablePath -like \"${DIR}\*\" } | ForEach-Object { Stop-Process -Id $$_.ProcessId -Force -ErrorAction SilentlyContinue }"'
  Pop $0
!macroend

Function .onInit
  ; 64 位视图：HKLM\Software\...\Uninstall 必须与 Program Files 安装位置一致（SetRegView 只能在
  ; Section/Function 内调用）。
  SetRegView 64
  ; 先按"当前用户"解析旧安装的位置（SetShellVarContext all 会改写 $APPDATA/$SMPROGRAMS 等 shell 变量）。
  StrCpy $R7 "$LOCALAPPDATA\${OLD_APPNAME}"
  ; 1) 旧版每用户安装（2026-12-15 之前）：装到 %LOCALAPPDATA%\FreeHand、注册表在 HKCU。
  ;    全机器安装无法原地升级它，先静默卸载，避免机器上留下两份 FreeHand.exe。
  IfFileExists "$R7\uninstall.exe" 0 legacy_cleanup
    nsExec::ExecToLog '"$R7\uninstall.exe" /S _?=$R7'
    Pop $0
  legacy_cleanup:
    ; 旧卸载器按设计保留 `.freehand-home`（用户数据），但自身或历史残留的 uninstall.exe / .bak 文件可能删不掉；
    ; 这里补删，否则下次升级又会探测到旧的 uninstall.exe 而重复触发卸载。只删具体文件名，不递归整个目录。
    Delete "$R7\uninstall.exe"
    Delete "$R7\freehand.exe.bak-before-header-fix"
    Delete "$R7\freehand.exe"
    Delete "$R7\freehand-desktop.exe"
    Delete "$R7\icon.ico"
    RMDir /r "$R7\web"
    RMDir "$R7"
  legacy_keys:
    ; 旧卸载器是以发起安装的用户身份写的 HKCU 项；提权后 HKCU 通常是同一个用户，仍删一次兜底。
    DeleteRegKey HKCU "${UNKEY}"
    DeleteRegKey HKCU "Software\${OLD_APPNAME}"
  SetShellVarContext all

  ; 1b) 旧品牌的机器安装（%ProgramFiles%\FreeHand + HKLM Uninstall\FreeHand）：先静默卸掉，再装 FreeHand-rs。
  ReadRegStr $R6 HKLM "${OLD_UNKEY}" "InstallLocation"
  StrCmp $R6 "" old_done 0
  StrCmp $R6 "$INSTDIR" old_done 0
  IfFileExists "$R6\uninstall.exe" 0 old_key_only
    IfSilent old_quiet_uninstall
    MessageBox MB_YESNO|MB_ICONQUESTION \
      "检测到旧版 ${OLD_APPNAME}（$R6）。$\r$\n$\r$\n先卸载旧版本再安装 ${APPNAME} ${version}？" \
      IDYES old_quiet_uninstall IDNO old_done
  old_quiet_uninstall:
    ; Only this installation's own processes (by executable path; F62): the old global `taskkill /IM` could
    ; kill another user's session or a CLI run of the same unified binary.
    !insertmacro KillProcessesUnder $R6
    nsExec::ExecToLog '"$R6\uninstall.exe" /S _?=$R6'
    Pop $0
  old_key_only:
    DeleteRegKey HKLM "${OLD_UNKEY}"
    DeleteRegKey HKLM "Software\${OLD_APPNAME}"
  old_done:

  ; 2) 已有的全机器安装（Program Files + HKLM）：保留原来的升级语义，问"卸载旧版/覆盖"；
  ;    静默安装直接结束进程后覆盖。
  IfFileExists "$INSTDIR\uninstall.exe" 0 no_previous
    StrCpy $R8 "未知版本"
    ReadRegStr $R9 HKLM "${UNKEY}" "DisplayVersion"
    StrCmp $R9 "" +2 0
      StrCpy $R8 $R9
    ; A silent upgrade overwrites instead of running the old uninstaller. Running it opened a second window on top
    ; of this one, which reads as the installer flashing; nothing in the old build has to be uninstalled any more
    ; now that the backend is a plain exe beside the shell. Ending the processes is what makes the overwrite work.
    IfSilent silent_upgrade
    MessageBox MB_YESNOCANCEL|MB_ICONQUESTION \
      "检测到已安装的 ${APPNAME} $R8。$\r$\n$\r$\n是：先卸载旧版本，再安装 ${version}$\r$\n否：直接覆盖安装$\r$\n取消：退出安装" \
      IDYES do_uninstall IDNO overwrite_upgrade
    Abort
  silent_upgrade:
    !insertmacro KillProcessesUnder $INSTDIR
    Goto no_previous
  overwrite_upgrade:
    ; "覆盖安装" also has to end the running shell/runtime first: `File` fails silently over a locked exe and
    ; would leave the new shell beside the old `freehand-rs.exe`.
    !insertmacro KillProcessesUnder $INSTDIR
    Goto no_previous
  do_uninstall:
    !insertmacro KillProcessesUnder $INSTDIR
    nsExec::ExecToLog '"$INSTDIR\uninstall.exe" /S _?=$INSTDIR'
    Pop $0
  no_previous:
FunctionEnd
Section "Install"
  SetShellVarContext all
  SetRegView 64
  SetOutPath "$INSTDIR"
  ; Electron shell + Rust runtime + the page, staged as one directory:
  ;   electron/freehand-desktop.exe  (Electron app, renamed from FreeHand-rs.exe)
  ;   electron/freehand-rs.exe       (unified Rust runtime)
  ;   electron/freehand-copilot-bridge.exe
  ;   electron/web/                  (the page served by the runtime)
  File /r "${srcdir}\electron\*.*"
  ; 旧版安装过独立的 freehand.exe 与历史 .bak：升级时清掉，安装目录里只保留当前文件。
  ; 不再 Delete "FreeHand-rs.exe"：Windows 不区分大小写，它与统一运行时 freehand-rs.exe 是同一个文件，
  ; 会把刚复制进来的运行时删掉（0.2.0.3/0.2.0.4 安装后安装目录缺 freehand-rs.exe 的根因）。
  Delete "$INSTDIR\freehand.exe"
  Delete "$INSTDIR\FreeHand.exe"
  Delete "$INSTDIR\*.bak-*"
!if "${icon}" != ""
  File /oname=icon.ico "${icon}"
!endif
  SetOutPath "$INSTDIR"

  WriteUninstaller "$INSTDIR\uninstall.exe"

  ; 全机器：SetShellVarContext all 让 $SMPROGRAMS 指向所有用户的开始菜单、$DESKTOP 指向公共桌面。
  CreateDirectory "$SMPROGRAMS\${APPNAME}"
  CreateShortCut "$SMPROGRAMS\${APPNAME}\${APPNAME}.lnk" "$INSTDIR\freehand-desktop.exe" "" "$INSTDIR\freehand-desktop.exe" 0
  CreateShortCut "$SMPROGRAMS\${APPNAME}\卸载 ${APPNAME}.lnk" "$INSTDIR\uninstall.exe"
  CreateShortCut "$DESKTOP\${APPNAME}.lnk" "$INSTDIR\freehand-desktop.exe" "" "$INSTDIR\freehand-desktop.exe" 0
  CreateShortCut "$SMPROGRAMS\${APPNAME}\${APPNAME} CLI.lnk" "$INSTDIR\freehand-rs.exe"

  ; 更新成功后清掉旧的已下载更新包（`…\.freehand-home\updates`，每次约 160 MB）。安装器从私有临时目录运行，
  ; 删的是旧下载，不是正在运行的自身。
  SetShellVarContext current
  RMDir /r "$LOCALAPPDATA\FreeHand-rs\.freehand-home\updates"
  RMDir /r "$LOCALAPPDATA\FreeHand\.freehand-home\updates"
  SetShellVarContext all

  WriteRegStr HKLM "${UNKEY}" "DisplayName" "${APPNAME}"
  WriteRegStr HKLM "${UNKEY}" "DisplayVersion" "${version}"
  WriteRegStr HKLM "${UNKEY}" "DisplayIcon" "$INSTDIR\freehand-desktop.exe"
  WriteRegStr HKLM "${UNKEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKLM "${UNKEY}" "Publisher" "FreeHand-rs"
  WriteRegStr HKLM "${UNKEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKLM "${UNKEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKLM "${UNKEY}" "NoModify" 1
  WriteRegDWORD HKLM "${UNKEY}" "NoRepair" 1

  ; Do **not** run ${GetSize} over "$INSTDIR": a checkout's `.freehand-home` can hold tens of thousands of files
  ; (measured 2026-12-12: 98,330), which made a 12 MB installer appear to "install for 5+ minutes". The app files'
  ; size is known at build time; Windows can live without the optional EstimatedSize value.

  WriteRegStr HKLM "Software\${APPNAME}" "InstallDir" "$INSTDIR"
SectionEnd

Section "Uninstall"
  SetShellVarContext all
  SetRegView 64
  ; 先结束可能还在跑的壳与 sidecar，否则目录删不掉（残留进程也是验收项）。
  ; nsExec, not ExecWait: ExecWait gives a console program a console window, which a silent uninstall shows as a
  ; black window flashing twice.
  !insertmacro KillProcessesUnder $INSTDIR

  ; 所有用户的快捷方式。
  Delete "$DESKTOP\${APPNAME}.lnk"
  Delete "$SMPROGRAMS\${APPNAME}\${APPNAME}.lnk"
  Delete "$SMPROGRAMS\${APPNAME}\${APPNAME} CLI.lnk"
  Delete "$SMPROGRAMS\${APPNAME}\卸载 ${APPNAME}.lnk"
  RMDir "$SMPROGRAMS\${APPNAME}"

  Delete "$INSTDIR\freehand-desktop.exe"
  Delete "$INSTDIR\freehand.exe"
  Delete "$INSTDIR\freehand-rs.exe"
  Delete "$INSTDIR\freehand-copilot-bridge.exe"
  Delete "$INSTDIR\icon.ico"
  ; 2026-12-11 的一次安装留下过 freehand.exe.bak-*，不属于本安装器；只删自己的文件名，不递归删目录，
  ; 以免误删用户或其他工具放在 Program Files\FreeHand 下的东西。
  Delete "$INSTDIR\freehand.exe.bak-before-header-fix"
  Delete "$INSTDIR\uninstall.exe"
  ; Electron app payload (resources/asar, locales, Chromium DLLs/paks/v8 snapshots).
  RMDir /r "$INSTDIR\resources"
  RMDir /r "$INSTDIR\locales"
  Delete "$INSTDIR\*.dll"
  Delete "$INSTDIR\*.pak"
  Delete "$INSTDIR\*.bin"
  Delete "$INSTDIR\*.dat"
  Delete "$INSTDIR\*.json"
  Delete "$INSTDIR\LICENSE*"
  RMDir /r "$INSTDIR\web"
  RMDir "$INSTDIR"

  ; The Electron profile, downloaded update installers and the shell logs are this installation's cache, not the
  ; person's work: remove them. `.freehand-home` (sessions, snapshots, credentials) is deliberately kept —
  ; uninstalling an app must not delete the conversations it produced. Resolve these in the *current user* context
  ; (SetShellVarContext all would point $APPDATA at ProgramData and miss it).
  SetShellVarContext current
  ; The runtime home is `$LOCALAPPDATA\FreeHand-rs\.freehand-home`; the Electron profile, `updates\` (large
  ; downloaded installers) and shell.log live inside it (C5), so the old paths directly under FreeHand-rs missed them.
  RMDir /r "$LOCALAPPDATA\FreeHand-rs\.freehand-home\updates"
  RMDir /r "$LOCALAPPDATA\FreeHand\.freehand-home\updates"
  RMDir /r "$LOCALAPPDATA\FreeHand-rs\.freehand-home\.electron"
  RMDir /r "$LOCALAPPDATA\FreeHand-rs\.freehand-home\.webview-data"
  Delete "$LOCALAPPDATA\FreeHand-rs\.freehand-home\shell.log"
  Delete "$LOCALAPPDATA\FreeHand-rs\.freehand-home\shell.log.1"
  Delete "$LOCALAPPDATA\FreeHand-rs\.freehand-home\shell-report.txt"
  ; Legacy layouts (older builds kept the cache beside the home, or under the old brand name).
  RMDir /r "$LOCALAPPDATA\FreeHand-rs\.webview-data"
  Delete "$LOCALAPPDATA\FreeHand-rs\shell.log"
  Delete "$LOCALAPPDATA\FreeHand-rs\shell.log.1"
  Delete "$LOCALAPPDATA\FreeHand-rs\shell-report.txt"
  RMDir /r "$LOCALAPPDATA\FreeHand\.freehand-home\.webview-data"
  Delete "$LOCALAPPDATA\FreeHand\.freehand-home\shell.log"
  Delete "$LOCALAPPDATA\FreeHand\.freehand-home\shell-report.txt"
  RMDir /r "$LOCALAPPDATA\FreeHand\.webview-data"
  Delete "$LOCALAPPDATA\FreeHand\shell.log"
  Delete "$LOCALAPPDATA\FreeHand\shell-report.txt"

  ; 全机器注册表（64 位视图 + 32 位视图兜底），以及旧版每用户安装留下的 HKCU 项。
  SetShellVarContext all
  DeleteRegKey HKLM "${UNKEY}"
  DeleteRegKey HKLM "Software\${APPNAME}"
  SetRegView 32
  DeleteRegKey HKLM "${UNKEY}"
  DeleteRegKey HKLM "Software\${APPNAME}"
  SetRegView 64
  DeleteRegKey HKCU "${UNKEY}"
  DeleteRegKey HKCU "Software\${APPNAME}"
SectionEnd
