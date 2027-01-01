; Tokyo Night theme for Firefellow's Windows NSIS installer and uninstaller.
; Included by Tauri's NSIS template via bundle.windows.nsis.installerHooks
; before MUI_PAGE_* macros are expanded.

!define MUI_HEADERIMAGE_RIGHT
!define MUI_HEADER_TRANSPARENT_TEXT
!define MUI_BGCOLOR "1a1b26"
!define MUI_TEXTCOLOR "c0caf5"
!define MUI_LICENSEPAGE_BGCOLOR "212535"
!define MUI_INSTFILESPAGE_COLORS "c0caf5 212535"

!define MUI_CUSTOMFUNCTION_GUIINIT FirefellowTokyoNightInit
!define MUI_CUSTOMFUNCTION_UNGUIINIT un.FirefellowTokyoNightInit

!macro FIREFELLOW_TOKYO_NIGHT_WINDOW
  ; Request Windows 10/11 immersive dark titlebar (DWMWA_USE_IMMERSIVE_DARK_MODE = 20).
  System::Call 'dwmapi::DwmSetWindowAttribute(p $HWNDPARENT, i 20, *i 1, i 4)'
  ; Main wizard frame (Tokyo Night bg #1a1b26, fg #c0caf5).
  SetCtlColors $HWNDPARENT 0xc0caf5 0x1a1b26
  ; Top header banner (1034), title (1037), subtitle (1038) in Tokyo Night panel #1d1f2d.
  GetDlgItem $1 $HWNDPARENT 1034
  SetCtlColors $1 0xc0caf5 0x1d1f2d
  GetDlgItem $1 $HWNDPARENT 1037
  SetCtlColors $1 0xc0caf5 0x1d1f2d
  GetDlgItem $1 $HWNDPARENT 1038
  SetCtlColors $1 0x8f98c3 0x1d1f2d
  ; Footer branding text (1028).
  GetDlgItem $1 $HWNDPARENT 1028
  SetCtlColors $1 0x8f98c3 0x1a1b26
!macroend

Function FirefellowTokyoNightInit
  !insertmacro FIREFELLOW_TOKYO_NIGHT_WINDOW
FunctionEnd

Function un.FirefellowTokyoNightInit
  !insertmacro FIREFELLOW_TOKYO_NIGHT_WINDOW
FunctionEnd
