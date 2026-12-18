# Recount src/**/*.rs lines, file count, and Architecture module lines
# so README.md numbers cannot drift silently.
param(
    [string]$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
)

$srcRoot = Join-Path $RepoRoot "src"
$files = Get-ChildItem -Path $srcRoot -Recurse -Filter "*.rs"
$totalLines = 0
foreach ($f in $files) {
    $totalLines += [System.IO.File]::ReadAllLines($f.FullName).Length
}

Write-Output ("src/**/*.rs: {0:N0} lines ({1} files)" -f $totalLines, $files.Count)

$modules = @(
    "epistemic.rs", "absentia.rs", "intent.rs", "cognitive_morphogenesis.rs",
    "morphogenesis.rs", "hebbian.rs", "resonance.rs", "predictive_cache.rs",
    "emotional_contagion.rs", "pattern_recognition.rs", "attention.rs",
    "reconsolidation.rs", "dream.rs"
)

foreach ($m in $modules) {
    $p = Join-Path $srcRoot $m
    if (Test-Path $p) {
        $lines = [System.IO.File]::ReadAllLines($p).Length
        Write-Output ("  {0,-28} {1,6:N0}" -f $m, $lines)
    }
}
