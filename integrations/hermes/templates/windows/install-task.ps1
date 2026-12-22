# Microscope living memory: autostart at logon, restart on failure.
$xml = Get-Content -Raw "$PSScriptRoot\microscope-living.xml"
Register-ScheduledTask -TaskName "MicroscopeLivingMemory" -Xml $xml -Force
Start-ScheduledTask -TaskName "MicroscopeLivingMemory"
Write-Host "Microscope living memory daemon installed and started."
