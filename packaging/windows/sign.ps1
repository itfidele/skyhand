# Called for the payload, NSIS uninstaller (before embedding), and setup.
# The private key is never passed in command-line arguments or stored in dist.
#Requires -Version 7.3
param([Parameter(Mandatory)][string]$Path)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$sdk = "${env:ProgramFiles(x86)}\Windows Kits\10\bin"
$tool = Get-ChildItem "$sdk\10.*\x64\signtool.exe" |
    Sort-Object { [version]$_.Directory.Parent.Name } | Select-Object -Last 1
if (-not $tool) { throw 'Install Windows SDK signing tools.' }
$cert = [System.Security.Cryptography.X509Certificates.X509Certificate2]::new(
    [Convert]::FromBase64String($env:WINDOWS_CERTIFICATE_BASE64),
    $env:WINDOWS_CERTIFICATE_PASSWORD)
# NSIS can pass a .tmp uninstaller. Always sign an .exe file so Windows
# recognizes the PE format. Replace the original only after verification.
$temp = [System.IO.Directory]::CreateTempSubdirectory('skyhand-sign-').FullName
$exe = "$temp\skyhand.exe"
try {
    Copy-Item -LiteralPath $Path -Destination $exe
    $signature = Set-AuthenticodeSignature -LiteralPath $exe -Certificate $cert -HashAlgorithm SHA256
    if ($signature.Status -ne 'Valid') { throw $signature.StatusMessage }
    & $tool.FullName timestamp /tr http://timestamp.digicert.com /td SHA256 $exe
    & $tool.FullName verify /pa /tw $exe
    Copy-Item -LiteralPath $exe -Destination $Path -Force
} finally {
    $cert.Dispose()
    Remove-Item -LiteralPath $temp -Recurse -Force
}
