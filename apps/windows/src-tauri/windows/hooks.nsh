; Up to 0.3.6 the app was called Music. An installation of that time is taken over where it is, instead of putting a second app beside it:
; its folder stays (the taskbar and running shortcuts point there), its name goes.
!ifndef OLDNAME
  !define OLDNAME "Music"
!endif
Var OldPlace

!macro NSIS_HOOK_PREINSTALL
  ReadRegStr $OldPlace HKCU "Software\${OLDNAME}\${OLDNAME}" ""
  ${If} $OldPlace != ""
    ${If} ${FileExists} "$OldPlace\music-windows.exe"
      ${If} $INSTDIR != $OldPlace
        SetOutPath $OldPlace
        RMDir "$INSTDIR" ; only when it is empty
        StrCpy $INSTDIR $OldPlace
      ${EndIf}
    ${Else}
      StrCpy $OldPlace ""
    ${EndIf}
  ${EndIf}
!macroend

!macro OLD_SHORTCUT FOLDER
  ${If} ${FileExists} "${FOLDER}\${OLDNAME}.lnk"
    !insertmacro IsShortcutTarget "${FOLDER}\${OLDNAME}.lnk" "$INSTDIR\music-windows.exe"
    Pop $0
    ${If} $0 = 1
      ${If} ${FileExists} "${FOLDER}\${PRODUCTNAME}.lnk"
        Delete "${FOLDER}\${OLDNAME}.lnk"
      ${Else}
        Rename "${FOLDER}\${OLDNAME}.lnk" "${FOLDER}\${PRODUCTNAME}.lnk"
      ${EndIf}
    ${EndIf}
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTINSTALL
  ${If} $OldPlace != ""
    !insertmacro OLD_SHORTCUT "$SMPROGRAMS"
    !insertmacro OLD_SHORTCUT "$DESKTOP"
    DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${OLDNAME}"
    DeleteRegKey HKCU "Software\${OLDNAME}\${OLDNAME}"
    DeleteRegKey /ifempty HKCU "Software\${OLDNAME}"
  ${EndIf}
!macroend
