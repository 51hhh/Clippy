[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Package,
    [Parameter(Mandatory)][string]$Application,
    [Parameter(Mandatory)][guid]$UpgradeCode
)
$ErrorActionPreference = 'Stop'
$packagePath = (Resolve-Path -LiteralPath $Package).Path

function Get-MsiString($Database, [string]$Query) {
    $view = $Database.GetType().InvokeMember('OpenView', 'InvokeMethod', $null, $Database, @($Query))
    try {
        [void]$view.GetType().InvokeMember('Execute', 'InvokeMethod', $null, $view, $null)
        $record = $view.GetType().InvokeMember('Fetch', 'InvokeMethod', $null, $view, $null)
        if ($null -eq $record) { throw "Missing MSI row for $Query" }
        try {
            $record.GetType().InvokeMember('StringData', 'GetProperty', $null, $record, @(1))
        } finally {
            [void][Runtime.InteropServices.Marshal]::ReleaseComObject($record)
        }
    } finally {
        [void][Runtime.InteropServices.Marshal]::ReleaseComObject($view)
    }
}

$installer = New-Object -ComObject WindowsInstaller.Installer
try {
    $database = $installer.GetType().InvokeMember('OpenDatabase', 'InvokeMethod', $null, $installer, @($packagePath, 0))
    try {
        $productFamily = Get-MsiString $database 'SELECT `Value` FROM `Property` WHERE `Property` = ''UpgradeCode'''
        $upgradeFamily = Get-MsiString $database 'SELECT `UpgradeCode` FROM `Upgrade` WHERE `ActionProperty` = ''WIX_UPGRADE_DETECTED'''
        if ([guid]$productFamily -ne $UpgradeCode -or [guid]$upgradeFamily -ne $UpgradeCode) {
            throw "MSI upgrade family mismatch: expected $UpgradeCode, product $productFamily, upgrade $upgradeFamily"
        }
        Write-Output "MSI upgrade family verified: $UpgradeCode"
    } finally {
        [void][Runtime.InteropServices.Marshal]::ReleaseComObject($database)
    }
} finally {
    [void][Runtime.InteropServices.Marshal]::ReleaseComObject($installer)
}

$payload = (New-Item -ItemType Directory -Path (Join-Path $env:RUNNER_TEMP "slint-ocr-$([guid]::NewGuid())")).FullName
try {
    $arguments = @('/a', ('"{0}"' -f $packagePath), ('TARGETDIR="{0}"' -f $payload), '/qn', '/norestart')
    $process = Start-Process msiexec.exe -ArgumentList $arguments -Wait -PassThru
    if ($process.ExitCode -ne 0) { throw "MSI payload extraction failed ($($process.ExitCode))" }

    $applicationFile = @(Get-ChildItem -LiteralPath $payload -Filter $Application -File -Recurse)
    if ($applicationFile.Count -ne 1) { throw "Expected one $Application in the extracted MSI" }
    $bundle = Join-Path $applicationFile[0].DirectoryName 'ocr'
    $verify = Join-Path $PSScriptRoot 'prepare-slint-ocr.py'
    python -B $verify --bundle $bundle
    if ($LASTEXITCODE -ne 0) { throw 'MSI OCR inventory check failed' }
    python -B $verify --bundle $bundle --smoke
    if ($LASTEXITCODE -ne 0) { throw 'MSI OCR smoke test failed' }
} finally {
    Remove-Item -LiteralPath $payload -Recurse -Force
}
