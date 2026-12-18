# Lightweight client for the resident Microscope HTTP bridge (`microscope-mem serve`)
# Avoids per-call CLI process startup and model reload overhead.
param(
    [ValidateSet("status", "recall", "find", "look", "remember")]
    [string]$Action = "status",
    [string]$Query = "",
    [string]$Text = "",
    [string]$Layer = "session",
    [int]$Importance = 5,
    [int]$K = 5,
    [string]$BaseUrl = "http://127.0.0.1:8080",
    [string]$ApiKey = $env:MICROSCOPE_API_KEY
)

$ErrorActionPreference = "Stop"
$headers = @{}
if ($ApiKey) {
    $headers["x-api-key"] = $ApiKey
}

switch ($Action) {
    "status" {
        Invoke-RestMethod -Uri "$BaseUrl/status" -Headers $headers -Method Get | ConvertTo-Json -Depth 5
    }
    "recall" {
        $q = [uri]::EscapeDataString($Query)
        Invoke-RestMethod -Uri "$BaseUrl/recall?query=$q&k=$K" -Headers $headers -Method Get | ConvertTo-Json -Depth 5
    }
    "find" {
        $q = [uri]::EscapeDataString($Query)
        Invoke-RestMethod -Uri "$BaseUrl/find?query=$q" -Headers $headers -Method Get | ConvertTo-Json -Depth 5
    }
    "look" {
        $q = [uri]::EscapeDataString($Query)
        Invoke-RestMethod -Uri "$BaseUrl/look?query=$q" -Headers $headers -Method Get | ConvertTo-Json -Depth 5
    }
    "remember" {
        $body = @{ text = $Text; layer = $Layer; importance = $Importance } | ConvertTo-Json
        Invoke-RestMethod -Uri "$BaseUrl/remember" -Headers $headers -Method Post -ContentType "application/json" -Body $body | ConvertTo-Json -Depth 5
    }
}
