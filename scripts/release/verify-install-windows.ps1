# Installs the freshly built Windows installer silently for the current user, checks what it installed, starts
# the app and checks it keeps running (and that starting it again does not start a second app), then
# uninstalls it silently and checks it is gone. Used by the release workflow before anything is published. The
# app runs on a throwaway data folder. A release build ignores the in-memory keystore switch, so the app may
# store a data key in Credential Manager: this script runs only on a throwaway GitHub Actions machine.
#
# usage: pwsh scripts/release/verify-install-windows.ps1 -Dist <folder with the release files>
param([Parameter(Mandatory = $true)][string]$Dist)

$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true') {
    Write-Host 'verify-install: runs only on a throwaway GitHub Actions machine: it installs the app and may write to Credential Manager'
    exit 2
}
$RunSeconds = 15
$SecondStartSeconds = 20
$UninstallSeconds = 60

function Say([string]$Text) { Write-Host "verify-install: $Text" }
function Fail([string]$Text) { Write-Host "verify-install: FAILED: $Text"; exit 1 }

$setup = @(Get-ChildItem -Path $Dist -Filter 'otpkeep_*_windows_amd64-setup.exe')
if ($setup.Count -ne 1) { Fail "expected one otpkeep_*_windows_amd64-setup.exe in $Dist, found $($setup.Count)" }
$setup = $setup[0].FullName
# The version in the file name, without a -rc.N suffix (the installer lists the release's base version or all of it).
$expected = ([System.IO.Path]::GetFileName($setup) -replace '^otpkeep_', '' -replace '_windows_amd64-setup\.exe$', '') -replace '-.*$', ''

$installDir = Join-Path $env:LOCALAPPDATA 'OTPKeep'
$exe = Join-Path $installDir 'otpkeep-app.exe'
$uninstaller = Join-Path $installDir 'uninstall.exe'
$uninstallKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\OTPKeep'
$startMenu = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs'

function Find-Shortcut { Get-ChildItem -Path $startMenu -Recurse -Filter 'OTPKeep.lnk' -ErrorAction SilentlyContinue }

# Install, silently and without administrator rights.
$install = Start-Process -FilePath $setup -ArgumentList '/S' -Wait -PassThru
if ($install.ExitCode -ne 0) { Fail "the installer exited with $($install.ExitCode)" }
if (-not (Test-Path $exe)) { Fail "$exe was not installed" }
if (-not (Test-Path $uninstaller)) { Fail "the uninstaller was not installed" }
if (-not (Find-Shortcut)) { Fail "no Start-menu shortcut was made" }
if (-not (Test-Path $uninstallKey)) { Fail "OTPKeep is not listed in Installed apps" }
$listed = (Get-ItemProperty $uninstallKey).DisplayVersion
if (-not ($listed -like "$expected*")) { Fail "Installed apps lists version $listed, expected $expected" }
Say "installed $listed for the current user in $installDir, with a Start-menu shortcut and an uninstaller"

# Start it on a throwaway data folder and keep it running.
$data = Join-Path ([System.IO.Path]::GetTempPath()) ("otpkeep-verify-" + [guid]::NewGuid())
New-Item -ItemType Directory -Path $data | Out-Null
$env:OTPKEEP_DATA_DIR = $data
$app = Start-Process -FilePath $exe -PassThru
Start-Sleep -Seconds $RunSeconds
if ($app.HasExited) { Fail "the app exited within ${RunSeconds}s with $($app.ExitCode)" }
Say "the app started and kept running for ${RunSeconds}s"

# Started again, it hands over to the running app and exits.
$again = Start-Process -FilePath $exe -PassThru
if (-not $again.WaitForExit($SecondStartSeconds * 1000)) {
    Stop-Process -Id $again.Id -Force
    Fail "a second start kept running beside the first"
}
if ($app.HasExited) { Fail "the first app exited when started again" }
Say "a second start handed over to the running app and exited"

Stop-Process -Id $app.Id -Force
$app.WaitForExit()
Remove-Item -Recurse -Force $data

# Uninstall silently. The uninstaller copies itself elsewhere and returns at once, so wait for the files to go.
$uninstall = Start-Process -FilePath $uninstaller -ArgumentList '/S' -Wait -PassThru
if ($uninstall.ExitCode -ne 0) { Fail "the uninstaller exited with $($uninstall.ExitCode)" }
$deadline = (Get-Date).AddSeconds($UninstallSeconds)
while (((Test-Path $exe) -or (Test-Path $uninstallKey)) -and ((Get-Date) -lt $deadline)) { Start-Sleep -Seconds 1 }
if (Test-Path $exe) { Fail "$exe is still there after uninstalling" }
if (Find-Shortcut) { Fail "the Start-menu shortcut is still there after uninstalling" }
if (Test-Path $uninstallKey) { Fail "OTPKeep is still listed in Installed apps after uninstalling" }
Say "uninstalled: program, shortcut and Installed apps entry removed"
Say "windows OK"
