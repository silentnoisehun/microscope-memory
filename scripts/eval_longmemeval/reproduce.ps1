# reproduce.ps1 — One-click LongMemEval-S benchmark reproduction (Windows)
# Usage:
#   .\scripts\eval_longmemeval\reproduce.ps1           # 60-question pilot
#   .\scripts\eval_longmemeval\reproduce.ps1 -Full     # full 500 questions
param([switch]$Full)

$ErrorActionPreference = "Stop"
$RepoRoot = Resolve-Path "$PSScriptRoot\..\.."
Set-Location $RepoRoot

$Bin  = if ($env:BIN) { $env:BIN } else { ".\microscope-mem.exe" }
$Data = "longmemeval_s_cleaned.json"
# The per-question embed build is the bottleneck; running the questions in
# parallel does not change a single measured number.
$Workers = if ($env:WORKERS) { $env:WORKERS } else { 4 }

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
    Write-Host "[1/5] Dataset already present: $Data"
}

# 2. Python deps
Write-Host "[2/5] Installing Python dependencies..." -ForegroundColor Yellow
pip install -q faiss-cpu sentence-transformers numpy

# 3. Binary
if (-not (Test-Path $Bin)) {
    Write-Host "[3/5] Downloading pre-built binary..." -ForegroundColor Yellow
    $url = "https://github.com/silentnoisehun/microscope-memory/releases/latest/download/microscope-mem.exe"
    Invoke-WebRequest -Uri $url -OutFile "microscope-mem.exe"
    $Bin = ".\microscope-mem.exe"
} else {
    Write-Host "[3/5] Binary found: $Bin"
}

# 4. Run
$env:PYTHONIOENCODING = "utf-8"
if ($Full) {
    $Eng   = "eng500_repro.json"
    $Fa    = "fa500_repro.json"
    $Input = $Data
    Write-Host "[4/5] Running full 500-question eval (~1h with $Workers workers)..." -ForegroundColor Yellow
} else {
    $Eng   = "eng60_repro.json"
    $Fa    = "fa60_repro.json"
    $Input = "sub60_repro.json"
    Write-Host "[4/5] Creating 60-question subset..." -ForegroundColor Yellow
    python scripts\eval_longmemeval\make_sub.py $Data $Input
}

Write-Host "      Running Microscope engine..."
python scripts\eval_longmemeval\run_engine_parallel.py $Input $Eng --bin $Bin --workers $Workers

Write-Host "      Running FAISS baseline..."
python scripts\eval_longmemeval\run_faiss_parallel.py $Input $Fa --workers $Workers

# 5. Score
Write-Host "[5/5] Scoring..." -ForegroundColor Yellow
Write-Host ""
python scripts\eval_longmemeval\score.py $Eng $Fa
Write-Host ""
Write-Host "Published (v1.4.9, pre-registered seed=123, 60q): ALL NDCG@10 62.4 vs FAISS 56.9 (+5.5)" -ForegroundColor Green
Write-Host "Protocol: docs/eval/PROTOCOL.md"
