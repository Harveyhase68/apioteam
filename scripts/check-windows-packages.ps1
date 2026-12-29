# Installs, starts and removes ApiOTeam, and checks what the portable build leaves behind.
# Meant for a clean machine such as a CI runner: it deletes the data of an installed ApiOTeam.
param([Parameter(Mandatory)] [string] $Installer, [Parameter(Mandatory)] [string] $Portable)
$ErrorActionPreference = 'Stop'
if (-not $env:CI) { throw 'This removes the local data of ApiOTeam and only runs in CI.' }

$app = Join-Path $env:LOCALAPPDATA 'ApiOTeam'
$data = Join-Path $env:LOCALAPPDATA 'io.github.harveyhase68.apioteam'

function Assert($condition, $text) {
    if (-not $condition) { throw "Failed: $text" }
    Write-Output "ok: $text"
}
function Wait-Until($condition) {
    foreach ($i in 1..60) { if (& $condition) { return $true }; Start-Sleep -Milliseconds 500 }
    return $false
}
function Test-Start($exe, $database) {
    $process = Start-Process $exe -PassThru
    Assert (Wait-Until { Test-Path $database }) "$exe creates $database"
    Assert (-not $process.HasExited) 'it keeps running'
    $process.CloseMainWindow() | Out-Null
    Assert ($process.WaitForExit(20000)) 'it closes'
}

$folder = Join-Path $env:RUNNER_TEMP 'portable'
Expand-Archive $Portable $folder
Test-Start (Join-Path $folder 'apioteam.exe') (Join-Path $folder 'data\apioteam.db')
foreach ($place in $env:LOCALAPPDATA, $env:APPDATA) {
    $left = Join-Path $place 'io.github.harveyhase68.apioteam'
    Assert (-not (Test-Path $left)) "the portable build leaves nothing in $place"
}

Start-Process $Installer '/S' -Wait
Assert (Test-Path "$app\apioteam.exe") 'the installer copies the application'
Assert (Test-Path "$app\THIRD-PARTY-LICENSES.txt") 'licenses are included'
Test-Start "$app\apioteam.exe" "$data\apioteam.db"
Start-Process "$app\uninstall.exe" '/S' -Wait
Assert (Wait-Until { -not (Test-Path "$app\apioteam.exe") }) 'it can be removed'
Assert (Test-Path "$data\apioteam.db") 'removing it keeps the data'
