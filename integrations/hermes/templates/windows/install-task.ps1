# Microscope living memory: autostart at logon, restart on failure.
# One scheduled task per Hermes profile.
$xml = Get-Content -Raw "$PSScriptRoot\microscope-living.xml"
Register-ScheduledTask -TaskName "MicroscopeLivingMemory-__PROFILE__" -Xml $xml -Force
Start-ScheduledTask -TaskName "MicroscopeLivingMemory-__PROFILE__"
Write-Host "Microscope living memory daemon installed and started for profile __PROFILE__."
