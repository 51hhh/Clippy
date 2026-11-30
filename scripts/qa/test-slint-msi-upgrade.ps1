#Requires -Version 7.0
$ErrorActionPreference = 'Stop'
$registry = 'HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall'
$data = Join-Path $env:APPDATA 'com.clippy.app'
$legacyCode = '{83C3A06F-0DAA-4C61-9D0E-A1CF6700B1A6}'

function Get-ClippyMsi {
    Get-ChildItem -LiteralPath $registry | ForEach-Object { Get-ItemProperty -LiteralPath $_.PSPath } | Where-Object {
        $_.DisplayName -eq 'Clippy' -and $_.Publisher -eq 'clippy' -and $_.WindowsInstaller -eq 1
    }
}

$userInstall = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Clippy'
if (@(Get-ClippyMsi).Count -or (Test-Path -LiteralPath $userInstall) -or (Test-Path -LiteralPath $data)) {
    throw 'This installer test requires a clean Windows VM'
}

$work = (New-Item -ItemType Directory -Path (Join-Path $env:RUNNER_TEMP "clippy-msi-upgrade-$([guid]::NewGuid())")).FullName
$destination = Join-Path $work 'Clippy Custom Location'
$msiexec = Join-Path ([Environment]::SystemDirectory) 'msiexec.exe'
$template = (Resolve-Path (Join-Path $PSScriptRoot '../../apps/slint/package-assets/windows/wix-main.wxs')).Path

function Invoke-Msi([string]$Mode, [string]$InputPath, [string]$Label, [string[]]$Properties = @()) {
    $log = Join-Path $work "$Label.log"
    $arguments = @($Mode, ('"{0}"' -f $InputPath), '/qn', '/norestart', '/l*v', ('"{0}"' -f $log)) + $Properties
    (Start-Process -FilePath $msiexec -ArgumentList $arguments -Wait -PassThru).ExitCode
}

function Build-Msi([string]$Label, [string]$Template) {
    $config = Join-Path $work "$Label.toml"
    $templatePath = $Template.Replace('\', '/')
    @"
name = "clippy"
product-name = "Clippy"
version = "0.2.99"
identifier = "com.clippy.app"
out-dir = "out-$Label"
binaries-dir = "."
binaries = [{ path = "clippy-app", main = true }]

[wix]
template = "$templatePath"

[windows]
allow-downgrades = false
"@ | Set-Content -LiteralPath $config -Encoding utf8
    cargo-packager --config $config --formats wix | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "Could not build $Label MSI fixture" }
    $files = @(Get-ChildItem -LiteralPath (Join-Path $work "out-$Label") -File -Filter '*.msi')
    if ($files.Count -ne 1) { throw "Expected one $Label MSI fixture" }
    $files[0].FullName
}

try {
    $legacy = Join-Path $work 'Clippy_0.1.21_x64.msi'
    Invoke-WebRequest -Uri 'https://github.com/51hhh/Clippy/releases/download/v0.1.21/Clippy_0.1.21_x64.msi' `
        -OutFile $legacy -TimeoutSec 180 -MaximumRetryCount 2 -RetryIntervalSec 2
    if ((Get-FileHash -LiteralPath $legacy -Algorithm SHA256).Hash -ne 'EAF504F04640A1B62D5FE8443436050B2CFD54B8764B3AE18D5BC215B20F977D') {
        throw 'The legacy MSI does not match the pinned release'
    }

    # 安装后的程序只记录启动参数，避免把桌面会话混进安装器验收。
    $source = Join-Path $work 'fixture.rs'
    @'
#![windows_subsystem = "windows"]
fn main() -> std::io::Result<()> {
    let data = std::path::PathBuf::from(std::env::var_os("APPDATA").unwrap()).join("com.clippy.app");
    let arguments = std::env::args().skip(1).collect::<Vec<_>>().join(" ");
    std::fs::write(data.join("fixture-started.txt"), arguments)
}
'@ | Set-Content -LiteralPath $source -Encoding utf8
    $binary = Join-Path $work 'clippy-app.exe'
    rustc --edition=2021 -C opt-level=2 -o $binary $source
    if ($LASTEXITCODE -ne 0) { throw 'Could not compile the MSI launch fixture' }

    $failureTemplate = Join-Path $work 'fail.wxs'
    (Get-Content -LiteralPath $template -Raw).Replace('</Product>', @'
        <CustomAction Id="FixtureFail" Error="Controlled Clippy upgrade failure"/>
        <InstallExecuteSequence>
            <Custom Action="FixtureFail" Before="InstallFinalize">NOT Installed</Custom>
        </InstallExecuteSequence>
    </Product>
'@) | Set-Content -LiteralPath $failureTemplate -Encoding utf8
    $failing = Build-Msi 'failure' $failureTemplate
    $candidate = Build-Msi 'candidate' $template

    $legacyArgs = @(('INSTALLDIR="{0}"' -f $destination))
    $status = Invoke-Msi '/i' $legacy 'legacy-install' $legacyArgs
    $old = @(Get-ClippyMsi)
    if ($status -ne 0 -or $old.Count -ne 1 -or $old[0].PSChildName -ne $legacyCode) {
        throw "Could not establish the v0.1.21 installation ($status)"
    }
    $installed = Join-Path $destination 'clippy-app.exe'
    $previousHash = (Get-FileHash -LiteralPath $installed -Algorithm SHA256).Hash
    $null = New-Item -ItemType Directory -Path $data
    $marker = Join-Path $data 'fixture-user-data.txt'
    'synthetic original data' | Set-Content -LiteralPath $marker -NoNewline
    $started = Join-Path $data 'fixture-started.txt'

    $upgradeArgs = @('AUTOLAUNCHAPP=True', 'LAUNCHAPPARGS="--open"')
    $status = Invoke-Msi '/i' $failing 'failed-upgrade' $upgradeArgs
    if ($status -ne 1603 -or -not (Select-String -LiteralPath (Join-Path $work 'failed-upgrade.log') -Pattern 'Executing op: CustomActionSchedule\(Action=FixtureFail|Action start .*: FixtureFail')) {
        throw "The deliberate failure was not reached ($status)"
    }
    $rolledBack = @(Get-ClippyMsi)
    if ($rolledBack.Count -ne 1 -or $rolledBack[0].PSChildName -ne $legacyCode -or
        (Get-FileHash -LiteralPath $installed -Algorithm SHA256).Hash -ne $previousHash -or (Test-Path -LiteralPath $started)) {
        throw 'Windows Installer did not restore the previous installation'
    }
    Write-Output 'MSI rollback restored the v0.1.21 file and uninstall entry'

    $status = Invoke-Msi '/i' $candidate 'successful-upgrade' $upgradeArgs
    $upgraded = @(Get-ClippyMsi)
    if ($status -ne 0 -or $upgraded.Count -ne 1 -or $upgraded[0].DisplayVersion -ne '0.2.99' -or
        $upgraded[0].InstallLocation.TrimEnd([char]'\') -ne $destination -or
        (Get-FileHash -LiteralPath $installed -Algorithm SHA256).Hash -ne (Get-FileHash -LiteralPath $binary -Algorithm SHA256).Hash) {
        throw "The MSI did not replace v0.1.21 in its original directory ($status)"
    }
    for ($attempt = 0; $attempt -lt 30 -and -not (Test-Path -LiteralPath $started); $attempt++) {
        Start-Sleep -Milliseconds 200
    }
    if ((Get-Content -LiteralPath $started -Raw) -ne '--open' -or
        (Get-Content -LiteralPath $marker -Raw) -ne 'synthetic original data') {
        throw 'The update failed to start the installed app or keep user data'
    }
    Write-Output 'MSI upgrade preserved the custom directory and data, then forwarded --open'
} catch {
    Get-ChildItem -LiteralPath $work -File -Filter '*.log' | ForEach-Object {
        Write-Output $_.Name
        Get-Content -LiteralPath $_.FullName -Tail 45
    }
    throw
} finally {
    Get-ClippyMsi | ForEach-Object { $null = Invoke-Msi '/x' $_.PSChildName 'teardown' }
    Remove-Item -LiteralPath $work -Recurse -Force
    if (Test-Path -LiteralPath $data) { Remove-Item -LiteralPath $data -Recurse -Force }
}
