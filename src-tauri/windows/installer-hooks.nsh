; What Glyphio writes to the user's registry after installation goes with it when it is removed:
; the login item, and the entries that let browsers find it. An update runs the old uninstaller
; too ($UpdateMode is 1 then), and must keep them.
!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $UpdateMode <> 1
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "Glyphio"
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run" "Glyphio"
    DeleteRegKey HKCU "Software\Google\Chrome\NativeMessagingHosts\io.glyphio.app"
    DeleteRegKey HKCU "Software\Chromium\NativeMessagingHosts\io.glyphio.app"
    DeleteRegKey HKCU "Software\Microsoft\Edge\NativeMessagingHosts\io.glyphio.app"
    DeleteRegKey HKCU "Software\BraveSoftware\Brave-Browser\NativeMessagingHosts\io.glyphio.app"
    DeleteRegKey HKCU "Software\Vivaldi\NativeMessagingHosts\io.glyphio.app"
    DeleteRegKey HKCU "Software\Mozilla\NativeMessagingHosts\io.glyphio.app"
  ${EndIf}
!macroend
