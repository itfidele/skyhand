# Build the workspace first, then run scripts/package-windows.ps1 VERSION.
param([Parameter(Mandatory)][ValidatePattern('^\d+\.\d+\.\d+(-[A-Za-z0-9][A-Za-z0-9.-]*)?$')][string]$Version)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
Set-Location "$PSScriptRoot\.."

$bin = if ($env:SKYHAND_BIN_DIR) { $env:SKYHAND_BIN_DIR } else { 'target\release' }
$files = New-Item -ItemType Directory -Force 'target\package'
Remove-Item "$files\*" -Force
$programs = 'skyhand-app.exe', 'skyhand.exe', 'skyhand-daemon.exe'
$programs | ForEach-Object { Copy-Item "$bin\$_" $files }
Copy-Item LICENSE "$files\LICENSE.txt"
Copy-Item "$bin\THIRD_PARTY_NOTICES.txt" $files

# Ship the C++ runtime beside the app, so that a clean PC needs no extra download.
$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$studio = & $vswhere -latest -products * -property installationPath
$runtime = Get-ChildItem "$studio\VC\Redist\MSVC\*\x64\Microsoft.VC*.CRT" |
    Sort-Object { [version]$_.Parent.Parent.Name } | Select-Object -Last 1
$runtimes = 'msvcp140.dll', 'vcruntime140.dll', 'vcruntime140_1.dll'
$runtimes | ForEach-Object { Copy-Item "$runtime\$_" $files }

# Everything else that the programs load must come with Windows.
$dumpbin = Get-ChildItem "$studio\VC\Tools\MSVC\*\bin\Hostx64\x64\dumpbin.exe" | Select-Object -Last 1
foreach ($program in $programs) {
    $needed = & $dumpbin /nologo /dependents "$files\$program" |
        Select-String '^\s+(\S+\.dll)\s*$' | ForEach-Object { $_.Matches[0].Groups[1].Value }
    if (-not $needed) { throw "Cannot read the libraries $program needs" }
    foreach ($dll in $needed) {
        $bundled = $runtimes -contains $dll
        $compiler = $dll -match '^(msvcp|vcruntime|vcomp|concrt|lib(gcc|stdc|winpthread))'
        $system = $dll -like 'api-ms-win-*' -or (Test-Path "$env:SystemRoot\System32\$dll")
        if (-not $bundled -and ($compiler -or -not $system)) { throw "$program needs $dll" }
    }
}

$numbers = "$(($Version -split '-')[0]).0"
$null = New-Item -ItemType Directory -Force dist
$output = "$PWD\dist\Skyhand-$Version-windows-x86_64-setup.exe"
& "${env:ProgramFiles(x86)}\NSIS\makensis.exe" /V2 /WX "/DVERSION=$Version" "/DNUMBERS=$numbers" `
    "/DFILES=$files" "/DOUTPUT=$output" packaging\windows\installer.nsi

# Install, start and remove it, as a user would. Use a folder with a space.
$target = "$env:RUNNER_TEMP\Skyhand test"
if (-not $env:RUNNER_TEMP) { Write-Host "Built $output. Skipped the install test outside CI."; return }
Start-Process $output "/S /D=$target" -Wait
$reported = & "$target\skyhand.exe" --version
if ($reported -ne "skyhand $Version") { throw "Installed program reports '$reported'" }
# Windows refuses to load this program at all if its manifest or a library is
# missing. The overlay helper rejects empty input with exit code 1.
$empty = New-TemporaryFile
$helper = Start-Process "$target\skyhand-app.exe" '__overlay' -RedirectStandardInput $empty -Wait -PassThru
if ($helper.ExitCode -ne 1) { throw "skyhand-app.exe failed to load: $($helper.ExitCode)" }
# _?= keeps the uninstaller in place, so that -Wait covers all of its work.
Start-Process "$target\uninstall.exe" "/S _?=$target" -Wait
if (Test-Path "$target\skyhand*.exe") { throw 'Uninstall left programs behind' }
Write-Host "Verified $output"
