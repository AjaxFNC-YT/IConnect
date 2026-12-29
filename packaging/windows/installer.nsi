Unicode true
SetCompressor /SOLID lzma
!include MUI2.nsh
!include FileFunc.nsh

!define KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\IConnect"

Name "IConnect"
OutFile "${OUTPUT}"
RequestExecutionLevel user
InstallDir "$LOCALAPPDATA\Programs\IConnect"
InstallDirRegKey HKCU "${KEY}" "InstallLocation"
ManifestDPIAware true

VIProductVersion "${VERSION}.0"
VIAddVersionKey ProductName "IConnect"
VIAddVersionKey FileDescription "IConnect setup"
VIAddVersionKey FileVersion "${VERSION}"
VIAddVersionKey ProductVersion "${VERSION}"
VIAddVersionKey LegalCopyright "GPL-3.0-or-later"

!define MUI_ICON "..\..\assets\icon.ico"
!define MUI_UNICON "..\..\assets\icon.ico"
!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN "$INSTDIR\iconnect.exe"
!define MUI_FINISHPAGE_TEXT "To connect by cable, IConnect needs Apple's USB driver. If you have neither Apple Devices nor iTunes, get Apple Devices from the Microsoft Store. Wi-Fi works without it."
!define MUI_FINISHPAGE_LINK "Open Apple Devices in the Microsoft Store"
!define MUI_FINISHPAGE_LINK_LOCATION "https://apps.microsoft.com/detail/9np83lwlpz9k"

!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

!macro CLOSED_FIRST prefix
Function ${prefix}ClosedFirst
    again:
    IfFileExists "$INSTDIR\iconnect.exe" 0 done
    ClearErrors
    FileOpen $0 "$INSTDIR\iconnect.exe" a
    IfErrors 0 close
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "Close IConnect first, then try again." /SD IDCANCEL IDRETRY again
    SetErrorLevel 2
    Quit
    close:
    FileClose $0
    done:
FunctionEnd
!macroend
!insertmacro CLOSED_FIRST ""
!insertmacro CLOSED_FIRST "un."

Section
    Call ClosedFirst
    SetOutPath "$INSTDIR"
    Delete "$INSTDIR\avcodec-*.dll"
    Delete "$INSTDIR\avutil-*.dll"
    Delete "$INSTDIR\swresample-*.dll"
    File "${FILES}\*.*"
    WriteUninstaller "$INSTDIR\uninstall.exe"
    CreateShortcut "$SMPROGRAMS\IConnect.lnk" "$INSTDIR\iconnect.exe"

    WriteRegStr HKCU "${KEY}" "DisplayName" "IConnect"
    WriteRegStr HKCU "${KEY}" "DisplayVersion" "${VERSION}"
    WriteRegStr HKCU "${KEY}" "DisplayIcon" "$INSTDIR\iconnect.exe"
    WriteRegStr HKCU "${KEY}" "Publisher" "The IConnect developers"
    WriteRegStr HKCU "${KEY}" "URLInfoAbout" "https://github.com/AjaxFNC-YT/IConnect"
    WriteRegStr HKCU "${KEY}" "InstallLocation" "$INSTDIR"
    WriteRegStr HKCU "${KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
    WriteRegStr HKCU "${KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
    WriteRegDWORD HKCU "${KEY}" "NoModify" 1
    WriteRegDWORD HKCU "${KEY}" "NoRepair" 1
    ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
    WriteRegDWORD HKCU "${KEY}" "EstimatedSize" $0
SectionEnd

Section "Uninstall"
    Call un.ClosedFirst
    Delete "$INSTDIR\iconnect.exe"
    Delete "$INSTDIR\avcodec-*.dll"
    Delete "$INSTDIR\avutil-*.dll"
    Delete "$INSTDIR\swresample-*.dll"
    Delete "$INSTDIR\LICENSE.txt"
    Delete "$INSTDIR\FFmpeg-LICENSE.txt"
    Delete "$INSTDIR\README.md"
    Delete "$INSTDIR\uninstall.exe"
    RMDir "$INSTDIR"
    Delete "$SMPROGRAMS\IConnect.lnk"
    DeleteRegKey HKCU "${KEY}"
SectionEnd
