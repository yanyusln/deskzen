; DeskZen NSIS installer hooks.
;
; The uninstaller runs PREUNINSTALL before deleting DeskZen's binaries, including the
; deskzen-watchdog.exe sidecar. If DeskZen was killed (or uninstalled while its native-icon
; restore failed), Explorer's "Show desktop icons" state can be left off. Run the bundled
; watchdog with no PID argument: it checks %APPDATA%\DeskZen\watchdog.flag, verifies the
; owner process is gone, and sends WM_COMMAND 0x7402 to restore the icons with retries.
; No marker / no owner match means it returns immediately, so a normal uninstall is a no-op.

!macro NSIS_HOOK_PREUNINSTALL
  IfFileExists "$INSTDIR\deskzen-watchdog.exe" 0 +2
    ExecWait '"$INSTDIR\deskzen-watchdog.exe"'
!macroend
