; With "Delete the application data" ticked, GT Beyond removes its own files and leaves the saves. Never
; on an update: the built game, the settings and the mods stay.
!macro NSIS_HOOK_PREUNINSTALL
  ${If} $DeleteAppDataCheckboxState = 1
  ${AndIf} $UpdateMode <> 1
    ExecWait '"$INSTDIR\${MAINBINARYNAME}.exe" --uninstall'
  ${EndIf}
!macroend
