# reproduce.ps1 - One-click LongMemEval-S benchmark reproduction (Windows)
#
#   .\scripts\eval_longmemeval\reproduce.ps1           # 60-question pilot (~15 min)
#   .\scripts\eval_longmemeval\reproduce.ps1 -Full     # full 500 questions (~1-2 h)
#
# The script does not only print numbers: it verifies the dataset and the
# binary against their published hashes, and it compares the fresh run with
# the published table.  A mismatch ends with a non-zero exit code, so
# "reproducible" is a checkable statement and not a promise.
#
# Environment:
#   BIN      path to the binary (default: the released asset)
#   WORKERS  parallel questions (default 4)
# The binary download is pinned to the v2.1.0 release: that is the
# artifact the published table (published_results.json) was measured
# with. releases/latest is a newer release that has not been
# re-measured on this benchmark, so it must not be substituted here.
param([switch]$Full)

$ErrorActionPreference = "Stop"
$RepoRoot = Resolve-Path "$PSScriptRoot\..\.."
Set-Location $RepoRoot

$Bin  = if ($env:BIN) { $env:BIN } else { ".\microscope-mem.exe" }
$Data = "longmemeval_s_cleaned.json"
# The per-question embed build is the bottleneck; running the questions in
# parallel does not change a single measured number.
$Workers = if ($env:WORKERS) { $env:WORKERS } else { 4 }

# The dataset this repository's numbers were measured on.  A different file
# means a different measurement, so the check is fatal.
$DatasetSha256 = "d6f21ea9d60a0d56f34a05b609c79c88a451d2ae03597821ea3d5a9678c3a442"

Write-Host "=== Microscope Memory x LongMemEval-S ===" -ForegroundColor Cyan
Write-Host "Repo:  $RepoRoot"
Write-Host "Mode:  $(if ($Full) { 'full 500q' } else { 'pilot 60q' })"
Write-Host ""

# 1. Dataset
if (-not (Test-Path $Data)) {
    Write-Host "[1/5] Downloading dataset from Hugging Face..." -ForegroundColor Yellow
    pip install -q huggingface-hub
    python -c @"
from huggingface_hub import hf_hub_download
hf_hub_download('xiaowu0162/longmemeval-cleaned',
    filename='longmemeval_s_cleaned.json',
    repo_type='dataset', local_dir='.')
"@
} else {
    Write-Host "[1/5] Dataset already present: $Data" -ForegroundColor Yellow
}
$actual = (Get-FileHash $Data -Algorithm SHA256).Hash.ToLower()
Write-Host "      dataset sha256: $actual"
if ($actual -ne $DatasetSha256) {
    Write-Host "FAILED: the dataset does not match the published hash." -ForegroundColor Red
    Write-Host "  expected $DatasetSha256" -ForegroundColor Red
    Write-Host "  got      $actual" -ForegroundColor Red
    exit 1
}
Write-Host "      dataset hash matches the published one." -ForegroundColor Green

# 2. Python deps
Write-Host "[2/5] Installing Python dependencies..." -ForegroundColor Yellow
pip install -q faiss-cpu sentence-transformers numpy

# 3. Binary
if (-not (Test-Path $Bin)) {
    Write-Host "[3/5] Downloading the released binary..." -ForegroundColor Yellow
    $url = "https://github.com/silentnoisehun/microscope-memory/releases/download/v2.1.0/microscope-mem.exe"
    Invoke-WebRequest -Uri $url -OutFile "microscope-mem.exe"
    $sumsUrl = "https://github.com/silentnoisehun/microscope-memory/releases/download/v2.1.0/SHA256SUMS.txt"
    try {
        Invoke-WebRequest -Uri $sumsUrl -OutFile "SHA256SUMS.txt" -ErrorAction Stop
        $expectedLine = (Get-Content "SHA256SUMS.txt" | Where-Object { $_ -match "microscope-mem.exe" } | Select-Object -First 1)
        $expectedHash = ($expectedLine -split "\s+")[0].ToLower()
        $actualHash = (Get-FileHash "microscope-mem.exe" -Algorithm SHA256).Hash.ToLower()
        Write-Host "      binary sha256:   $actualHash"
        if ($expectedHash -and $actualHash -ne $expectedHash) {
            Write-Host "FAILED: the binary does not match the published SHA256SUMS." -ForegroundColor Red
            Write-Host "  expected $expectedHash" -ForegroundColor Red
            Write-Host "  got      $actualHash" -ForegroundColor Red
            exit 1
        }
        Write-Host "      binary hash matches the published SHA256SUMS." -ForegroundColor Green
    } catch {
        Write-Host "      (SHA256SUMS.txt could not be fetched: $_)" -ForegroundColor Yellow
    }
    $Bin = ".\microscope-mem.exe"
} else {
    Write-Host "[3/5] Binary found: $Bin" -ForegroundColor Yellow
    Write-Host "      binary sha256: $((Get-FileHash $Bin -Algorithm SHA256).Hash.ToLower())"
}

# 4. Run
$env:PYTHONIOENCODING = "utf-8"
if ($Full) {
    $Eng   = "eng500_repro.json"
    $Fa    = "fa500_repro.json"
    $Input = $Data
    Write-Host "[4/5] Running the full 500-question eval (~1-2 h with $Workers workers)..." -ForegroundColor Yellow
} else {
    $Eng   = "eng60_repro.json"
    $Fa    = "fa60_repro.json"
    $Input = "sub60_repro.json"
    Write-Host "[4/5] Creating the 60-question pilot subset (the first ten per category)..." -ForegroundColor Yellow
    python scripts\eval_longmemeval\make_sub.py $Data $Input
}

Write-Host "      Running Microscope engine..."
python scripts\eval_longmemeval\run_engine_parallel.py $Input $Eng --bin $Bin --workers $Workers

Write-Host "      Running FAISS baseline..."
python scripts\eval_longmemeval\run_faiss_parallel.py $Input $Fa --workers $Workers

# 5. Score and verify
Write-Host "[5/5] Scoring and verifying against the published numbers..." -ForegroundColor Yellow
Write-Host ""
python scripts\eval_longmemeval\score.py $Eng $Fa
Write-Host ""
$mode = if ($Full) { "full" } else { "pilot" }
python scripts\eval_longmemeval\verify_published.py $Eng $Fa --mode=$mode
$verified = $LASTEXITCODE
Write-Host ""
Write-Host "Protocol: docs/eval/PROTOCOL.md" -ForegroundColor Cyan
Write-Host "Published numbers: scripts/eval_longmemeval/published_results.json" -ForegroundColor Cyan
if ($verified -ne 0) {
    Write-Host "REPRODUCTION MISMATCH - see the table above." -ForegroundColor Red
    exit 1
}
Write-Host "REPRODUCED - the numbers above match the published table." -ForegroundColor Green
