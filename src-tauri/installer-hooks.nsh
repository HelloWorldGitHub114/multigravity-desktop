; 按界面语言选择 Windows 字体，统一标题、按钮和正文。
SetFont /LANG=1033 "Segoe UI" 9
SetFont /LANG=2052 "Microsoft YaHei UI" 9
SetFont /LANG=1028 "Microsoft JhengHei UI" 9
!define MUI_TEXTCOLOR "202331"

LangString MGWelcomeText 1033 "Set up Multigravity Desktop to manage your local mgy gateway and pair your phone.$\r$\n$\r$\nClick Next to choose the installation folder."
LangString MGWelcomeText 2052 "在电脑上管理 mgy 网关，用手机扫码配对。$\r$\n$\r$\n点击“下一步”选择安装位置。"
LangString MGWelcomeText 1028 "在電腦上管理 mgy 閘道，使用手機掃描 QR Code 完成配對。$\r$\n$\r$\n按一下「下一步」選擇安裝位置。"
!define MUI_WELCOMEPAGE_TEXT "$(MGWelcomeText)"
LangString MGFinishText 1033 "Multigravity Desktop is ready to use. You can open it from the Start menu."
LangString MGFinishText 2052 "Multigravity Desktop 已安装。你可以从开始菜单打开它。"
LangString MGFinishText 1028 "Multigravity Desktop 已安裝。你可以從「開始」功能表開啟它。"
!define MUI_FINISHPAGE_TEXT "$(MGFinishText)"

; 页眉右侧放置品牌标志，左侧留给本地化标题和说明。
!define MUI_HEADERIMAGE_RIGHT
!define MUI_CUSTOMFUNCTION_GUIINIT MGHeader
!define MUI_CUSTOMFUNCTION_UNGUIINIT un.MGHeader

LangString MGWelcomeTitle 1033 "Install Multigravity Desktop"
LangString MGWelcomeTitle 2052 "安装 Multigravity Desktop"
LangString MGWelcomeTitle 1028 "安裝 Multigravity Desktop"
LangString MGFinishTitle 1033 "Multigravity Desktop installed"
LangString MGFinishTitle 2052 "Multigravity Desktop 安装完成"
LangString MGFinishTitle 1028 "Multigravity Desktop 安裝完成"
!define MUI_WELCOMEPAGE_TITLE "$(MGWelcomeTitle)"
!define MUI_FINISHPAGE_TITLE "$(MGFinishTitle)"

; Tauri 复用完成页的 Readme 复选框，让用户按需创建桌面快捷方式。
!macro NSIS_HOOK_PREFINISHPAGE
  !define MUI_FINISHPAGE_SHOWREADME_NOTCHECKED
!macroend

; MUI 默认按最近邻缩放。用原图和控件的实际尺寸进行 HALFTONE 采样。
; 侧图的句柄交给 MUI 随页面回收，页眉随外层窗口释放。
!macro MGScaleBitmap control path result
  System::Store "S"
  StrCpy $0 ${control}
  System::Call 'user32::GetClientRect(p r0, @r1)'
  System::Call '*$1(i,i,i.r3,i.r4)'
  System::Call 'user32::LoadImageW(p0,w "${path}",i0,i0,i0,i0x2010)p.r1'
  StrCpy $9 0
  ${If} $1 P<> 0
    System::Call 'gdi32::GetObjectW(p r1,i32,@r2)'
    System::Call '*$2(i,i.r5,i.r6)'
    System::Call 'user32::GetDC(p r0)p.r2'
    System::Call 'gdi32::CreateCompatibleDC(p r2)p.r7'
    System::Call 'gdi32::CreateCompatibleDC(p r2)p.r8'
    System::Call 'gdi32::CreateCompatibleBitmap(p r2,i r3,i r4)p.r9'
    System::Call 'user32::ReleaseDC(p r0,p r2)'
    System::Call 'gdi32::SelectObject(p r7,p r1)'
    System::Call 'gdi32::SelectObject(p r8,p r9)'
    System::Call 'gdi32::SetStretchBltMode(p r8,i4)'
    System::Call 'gdi32::SetBrushOrgEx(p r8,i0,i0,p0)'
    System::Call 'gdi32::StretchBlt(p r8,i0,i0,i r3,i r4,p r7,i0,i0,i r5,i r6,i0x00CC0020)i.r2'
    System::Call 'gdi32::DeleteDC(p r7)'
    System::Call 'gdi32::DeleteDC(p r8)'
    System::Call 'gdi32::DeleteObject(p r1)'
    ${If} $2 <> 0
      SendMessage $0 ${STM_SETIMAGE} ${IMAGE_BITMAP} $9 $1
      System::Call 'gdi32::DeleteObject(p r1)'
    ${Else}
      System::Call 'gdi32::DeleteObject(p r9)'
      StrCpy $9 0
    ${EndIf}
  ${EndIf}
  StrCpy ${result} $9
  System::Store "L"
!macroend

; 欢迎页与完成页使用 nsDialogs 的位图入口，缩放失败时回退到内置绘制。
!macro MGWizardBitmap control path result
  !insertmacro MGScaleBitmap ${control} "${path}" ${result}
  ${If} ${result} P= 0
    !insertmacro __NSD_SetStretchedImage ${control} "${path}" ${result}
  ${EndIf}
!macroend
!define /redef NSD_SetStretchedImage "!insertmacro MGWizardBitmap"

Var MGHeaderBitmap
!macro MGHeaderCallbacks prefix
  Function ${prefix}MGHeader
    !insertmacro MGScaleBitmap $mui.Header.Image "$PLUGINSDIR\modern-header.bmp" $MGHeaderBitmap
  FunctionEnd

  Function ${prefix}.onGUIEnd
    ${NSD_FreeImage} $MGHeaderBitmap
  FunctionEnd
!macroend
!insertmacro MGHeaderCallbacks ""
!insertmacro MGHeaderCallbacks "un."
