# Build the workspace first, then run scripts/package-windows.ps1 VERSION.
#Requires -Version 7.3
param([Parameter(Mandatory)][ValidatePattern('^\d+\.\d+\.\d+(-[A-Za-z0-9][A-Za-z0-9.-]*)?$')][string]$Version)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
Set-Location "$PSScriptRoot\.."

if ($env:REQUIRE_WINDOWS_SIGNING -and $env:REQUIRE_WINDOWS_SIGNING -notin 'true','false','1','0') {
    throw 'REQUIRE_WINDOWS_SIGNING must be true or false.'
}
$sign = $env:REQUIRE_WINDOWS_SIGNING -in 'true','1' -or $env:WINDOWS_CERTIFICATE_BASE64 -or $env:WINDOWS_CERTIFICATE_PASSWORD
if ($sign -and (-not $env:WINDOWS_CERTIFICATE_BASE64 -or -not $env:WINDOWS_CERTIFICATE_PASSWORD)) {
    throw 'Signing requires both WINDOWS_CERTIFICATE_BASE64 and WINDOWS_CERTIFICATE_PASSWORD.'
}
$bin = if ($env:SKYHAND_BIN_DIR) { $env:SKYHAND_BIN_DIR } else { 'target\release' }
if ((Get-Item "$bin\THIRD_PARTY_NOTICES.txt").Length -eq 0) { throw 'Missing third-party notices.' }
$work = [System.IO.Directory]::CreateTempSubdirectory('skyhand-').FullName
$files = (New-Item -ItemType Directory "$work\package").FullName
$programs = 'skyhand-app.exe', 'skyhand.exe', 'skyhand-daemon.exe'
$programs | ForEach-Object { Copy-Item "$bin\$_" $files }
Copy-Item LICENSE "$files\LICENSE.txt"
Copy-Item "$bin\THIRD_PARTY_NOTICES.txt" $files

# Ship the C++ runtime beside the app, so that a clean PC needs no extra download.
$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$studio = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if (-not $studio) { throw 'Install Visual Studio C++ build tools.' }
$runtime = Get-ChildItem "$studio\VC\Redist\MSVC\14.*\x64\Microsoft.VC*.CRT" |
    Sort-Object { [version]$_.Parent.Parent.Name } | Select-Object -Last 1
if (-not $runtime) { throw 'Install the Visual C++ x64 redistributable files.' }
$runtimes = 'msvcp140.dll', 'vcruntime140.dll', 'vcruntime140_1.dll'
$runtimes | ForEach-Object { Copy-Item "$($runtime.FullName)\$_" $files }

# Everything else that the programs load must come with Windows.
$dumpbin = Get-ChildItem "$studio\VC\Tools\MSVC\*\bin\Hostx64\x64\dumpbin.exe" | Select-Object -Last 1
if (-not $dumpbin) { throw 'Visual Studio dumpbin.exe is required.' }
foreach ($program in $programs) {
    $headers = & $dumpbin.FullName /nologo /headers "$files\$program"
    if (-not ($headers -match '^\s*8664\s')) { throw "$program is not a Windows x86_64 binary" }
    $needed = & $dumpbin.FullName /nologo /dependents "$files\$program" |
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
$output = "$work\Skyhand-$Version-windows-x86_64-setup.exe"
$options = @('/V2', '/WX', "/DVERSION=$Version", "/DNUMBERS=$numbers", "/DFILES=$files", "/DOUTPUT=$output")
try {
    if ($sign) {
        foreach ($program in $programs) { & .\packaging\windows\sign.ps1 "$files\$program" }
        $options += "/DSIGN=$PWD\packaging\windows\sign.ps1"
    } else {
        Write-Host 'Building a preview without Authenticode signatures.'
    }
    & "${env:ProgramFiles(x86)}\NSIS\makensis.exe" @options packaging\windows\installer.nsi
    if ($sign) { & .\packaging\windows\sign.ps1 $output }
} finally {
    $env:WINDOWS_CERTIFICATE_BASE64 = $null
    $env:WINDOWS_CERTIFICATE_PASSWORD = $null
}

function Invoke-PackageTest([string]$Path, [string]$Arguments) {
    $process = Start-Process -FilePath $Path -ArgumentList $Arguments -Wait -PassThru
    if ($process.ExitCode -ne 0) { throw "$Path exited with code $($process.ExitCode)" }
}

# Only exercise installer, upgrade, and removal on a disposable hosted runner.
if ($env:GITHUB_ACTIONS -eq 'true' -and $env:RUNNER_ENVIRONMENT -eq 'github-hosted') {
    $target = "$work\Skyhand test"
    $env:SKYHAND_HOME = "$work\test-home"
    Invoke-PackageTest $output "/S /D=$target"
    Invoke-PackageTest $output "/S /D=$target"
    $info = [System.Diagnostics.FileVersionInfo]::GetVersionInfo("$target\skyhand-app.exe")
    if ($info.CompanyName -ne 'Nexttek' -or $info.ProductName -ne 'Skyhand' -or $info.ProductVersion -ne $Version) {
        throw "Invalid application metadata: $($info.ProductName) $($info.ProductVersion)"
    }
    $reported = & "$target\skyhand.exe" --version
    if ($reported -ne "skyhand $Version") { throw "Installed program reports '$reported'" }
    Invoke-PackageTest "$target\skyhand-app.exe" '--version'
    Invoke-PackageTest "$target\skyhand-daemon.exe" '--version'
    if ($sign) {
        foreach ($program in ($programs + 'uninstall.exe')) {
            $signature = Get-AuthenticodeSignature -LiteralPath "$target\$program"
            if ($signature.Status -ne 'Valid' -or -not $signature.TimeStamperCertificate) {
                throw "Missing trusted, timestamped signature on $program"
            }
        }
    }
    # _?= keeps the uninstaller in place so -Wait covers all of its work.
    Invoke-PackageTest "$target\uninstall.exe" "/S _?=$target"
    if (Test-Path "$target\skyhand*.exe") { throw 'Uninstall left programs behind' }
    Write-Host 'Verified installation, upgrade, version and removal.'
} elseif ($env:GITHUB_ACTIONS -eq 'true') {
    throw 'Installer tests require a disposable GitHub-hosted runner.'
} else {
    Write-Host 'Skipped installation outside CI.'
}
Move-Item $output -Destination dist -Force
Remove-Item -LiteralPath $work -Recurse -Force
Write-Host "Built dist\Skyhand-$Version-windows-x86_64-setup.exe"
