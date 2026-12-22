# Full install on Windows: provider + empty home + living daemon autostart.
pip install "$PSScriptRoot\.."
hermes-microscope setup --yes @args
hermes-microscope install-service
Write-Host "Done. Health: hermes-microscope health"
