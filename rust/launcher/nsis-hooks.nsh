; With "Delete the application data" ticked, GT Beyond removes its own files and leaves the saves. Never
; on an update: the built game, the settings and the mods stay.
!macro NSIS_HOOK_PREUNINSTALL
  ${If} $DeleteAppDataCheckboxState = 1
  ${AndIf} $UpdateMode <> 1
    ExecWait '"$INSTDIR\${MAINBINARYNAME}.exe" --uninstall'
  ${EndIf}
!macroend

; A new version is laid over the old one. What only the old one had would stay, and the build of the game takes in
; every header of this folder: it is made anew. Not while GT Beyond runs, which may still refuse to close.
!macro NSIS_HOOK_PREINSTALL
  !insertmacro CheckIfAppIsRunning "$INSTDIR\${MAINBINARYNAME}.exe" "${PRODUCTNAME}"
  ; The names of 50000 files on the screen take longer than the files themselves; the bar moves on without them.
  SetDetailsPrint none
  RMDir /r "$INSTDIR\game-source"
!macroend

!macro NSIS_HOOK_POSTINSTALL
  SetDetailsPrint lastused
!macroend
