[CmdletBinding()]
param(
    [switch]$FrontendOnly,
    [switch]$RecordingQa,
    [switch]$Quick,
    [ValidateSet('Current', 'All', 'Core', 'Legacy', 'Slint')]
    [string]$Segment = 'Current'
)

$ErrorActionPreference = 'Stop'
$repository = Split-Path -Parent $PSScriptRoot
$script:passed = 0
$script:failed = 0
$script:skipped = 0

function Invoke-Check {
    param([string]$Name, [string]$Directory, [scriptblock]$Command)
    Write-Host "[RUN] $Name"
    Push-Location -LiteralPath $Directory
    try {
        $global:LASTEXITCODE = 0
        & $Command
        if ($LASTEXITCODE -ne 0) { throw "Command exited with $LASTEXITCODE" }
        $script:passed++
        Write-Host "[PASS] $Name"
    } catch {
        $script:failed++
        Write-Host "[FAIL] ${Name}: $_"
    } finally {
        Pop-Location
    }
}

function Skip-Check {
    param([string]$Name)
    $script:skipped++
    Write-Host "[SKIP] $Name"
}

function Require-Command {
    param([string]$Name, [string]$Hint)
    if (-not (Get-Command $Name -ErrorAction SilentlyContinue)) {
        throw "Missing ${Name}: $Hint"
    }
}

try {
    if ($env:OS -ne 'Windows_NT') { throw 'Run this gate on native Windows.' }
    if ($FrontendOnly -and $RecordingQa) { throw 'FrontendOnly cannot include RecordingQa.' }
    if ($FrontendOnly -and $Segment -notin @('All', 'Legacy')) {
        throw 'FrontendOnly requires the Legacy or All segment.'
    }
    if ($Quick -and $Segment -notin @('All', 'Legacy')) {
        throw 'Quick only applies to the Legacy or All segment.'
    }
    $runCore = $Segment -in @('Current', 'All', 'Core')
    $runLegacy = $Segment -in @('All', 'Legacy')
    $runSlint = $Segment -in @('Current', 'All', 'Slint')
    if ($FrontendOnly) {
        $runCore = $false
        $runLegacy = $true
        $runSlint = $false
    }
    if ($RecordingQa -and -not $runLegacy) {
        throw 'RecordingQa requires the Legacy or All segment.'
    }
    if ($runLegacy -or $runSlint) {
        Require-Command node.exe 'Install Node.js >= 22.12.'
        $nodeVersion = & node.exe -p 'process.versions.node'
        if ($LASTEXITCODE -ne 0 -or [version]$nodeVersion -lt [version]'22.12.0') {
            throw 'Node.js >= 22.12 is required.'
        }
    }
    if ($runLegacy) {
        Require-Command npm.cmd 'Install Node.js >= 22.12.'
    }
    if ($runCore -or $runSlint -or ($runLegacy -and -not $FrontendOnly)) {
        Require-Command cargo.exe 'Install Rust MSVC and Visual Studio C++ Build Tools + Windows SDK.'
        Require-Command rustc.exe 'Install Rust MSVC.'
        $rustInfo = & rustc.exe -vV
        if ($LASTEXITCODE -ne 0 -or -not ($rustInfo -match 'host: .*windows-msvc')) {
            throw 'The native Rust MSVC host toolchain is required.'
        }
    }
    if (($runLegacy -and -not $FrontendOnly) -or $runSlint) {
        Require-Command python.exe 'Install Python 3; WindowsApps aliases are insufficient.'
        & python.exe -c 'import sys; assert sys.version_info.major == 3'
        if ($LASTEXITCODE -ne 0) { throw 'A working Python 3 interpreter is required.' }
    }
    if ($RecordingQa -or $runSlint) {
        foreach ($command in @('sh.exe', 'make.exe', 'diff.exe', 'perl.exe', 'nasm.exe', 'msbuild.exe', 'cmake.exe')) {
            Require-Command $command 'See docs/windows-development.md for the recording source-build toolchain.'
        }
        $clangCommand = Get-Command clang.exe -ErrorAction SilentlyContinue
        $libclangDirectory = if ($env:LIBCLANG_PATH) {
            $env:LIBCLANG_PATH
        } elseif ($clangCommand) {
            Split-Path -Parent $clangCommand.Source
        } else {
            throw 'Install LLVM libclang and set LIBCLANG_PATH to its bin directory.'
        }
        if (-not (Test-Path -LiteralPath (Join-Path $libclangDirectory 'libclang.dll') -PathType Leaf)) {
            throw 'libclang.dll is required for the VP9 source-build bindings; set LIBCLANG_PATH.'
        }
        Require-Command rustup.exe 'Install rustup and llvm-tools-preview.'
        $components = & rustup.exe component list --installed
        if ($LASTEXITCODE -ne 0 -or -not ($components -match '^llvm-tools')) {
            throw 'Install llvm-tools-preview using rustup component add llvm-tools-preview.'
        }
    }
} catch {
    Write-Host "[FAIL] Prerequisites: $_"
    exit 1
}

$scope = if ($FrontendOnly) {
    'frontend only (partial)'
} elseif ($Segment -eq 'All') {
    'core + legacy + Slint'
} elseif ($Segment -eq 'Current') {
    'core + Slint (v2.0 current)'
} else {
    "$($Segment.ToLowerInvariant()) only (partial)"
}
if ($RecordingQa) { $scope += ' + recording-windows-av-qa' }
if ($Quick) { $scope += ' (production build skipped)' }
$partialEvidence = $FrontendOnly -or $Segment -notin @('Current', 'All')
Write-Host "Windows gate scope: $scope"
Write-Host $(if ($partialEvidence) { 'Evidence level: partial; not a complete local gate.' } else { 'Evidence level: complete native Windows gate.' })
Write-Host 'Linux WebKit/Xvfb pixel smoke, installers and desktop QA require separate evidence.'

$backend = Join-Path $repository 'apps/legacy-tauri/native'
$frontend = Join-Path $repository 'apps/legacy-tauri/frontend'

if ($runCore) {
    Invoke-Check 'Shared Rust format' $repository { & cargo.exe fmt -p clippy-capture -p clippy-core -p clippy-media -p clippy-ocr-protocol -p clippy-platform -p clippy-private-files -p clippy-storage -p clippy-translate -p clippy-update -p clippy-vision -- --check }
    Invoke-Check 'Shared Rust check' $repository { & cargo.exe check --locked -p clippy-capture -p clippy-core -p clippy-media -p clippy-ocr-protocol -p clippy-platform -p clippy-private-files -p clippy-storage -p clippy-translate -p clippy-update -p clippy-vision --all-targets }
    Invoke-Check 'Shared Rust clippy' $repository { & cargo.exe clippy --locked -p clippy-capture -p clippy-core -p clippy-media -p clippy-ocr-protocol -p clippy-platform -p clippy-private-files -p clippy-storage -p clippy-translate -p clippy-update -p clippy-vision --all-targets -- -D warnings }
    Invoke-Check 'Shared Rust tests' $repository { & cargo.exe test --locked -p clippy-capture -p clippy-core -p clippy-media -p clippy-ocr-protocol -p clippy-platform -p clippy-private-files -p clippy-storage -p clippy-translate -p clippy-update -p clippy-vision }
}

if ($runSlint -or ($runLegacy -and -not $FrontendOnly)) {
    Invoke-Check 'Windows WGC capture tests' $backend {
        & cargo.exe test --locked --manifest-path vendor/xcap/Cargo.toml --lib --features wgc platform::wgc_
    }
}

if ($runLegacy -and -not $FrontendOnly) {
    Invoke-Check 'OCR quality contract' $repository {
        & python.exe -B -m unittest discover -s apps/legacy-tauri/native/ocr-sidecar -p 'test_quality*.py' -v
    }
    Invoke-Check 'OCR visual paragraph fallback' $repository {
        & python.exe -B -m unittest discover -s apps/legacy-tauri/native/ocr-sidecar -p test_visual_paragraphs.py -v
    }
    Invoke-Check 'Smart erase feasibility evidence' $repository { & python.exe -B scripts/smart-erase/verify_evidence.py }
    Invoke-Check 'Legacy Rust format' $repository { & cargo.exe fmt -p clippy-app -p arboard -- --check }
    Invoke-Check 'Vendored xcap format' $backend { & cargo.exe fmt --manifest-path vendor/xcap/Cargo.toml -- --check }
    Invoke-Check 'Native Rust check' $backend { & cargo.exe check --locked --all-targets }
    Invoke-Check 'Native Rust clippy' $backend { & cargo.exe clippy --locked --all-targets -- -D warnings }
    Invoke-Check 'Vendored WGC clippy' $backend {
        & cargo.exe clippy --locked --manifest-path vendor/xcap/Cargo.toml --lib --tests --features wgc -- -D warnings
    }
    Invoke-Check 'Windows registry build buffer tests' $backend {
        & cargo.exe test --locked --manifest-path vendor/xcap/Cargo.toml --lib --features wgc platform::registry_build::tests
    }
    Invoke-Check 'Native Rust tests' $backend { & cargo.exe test --locked }
    Invoke-Check 'Windows CF_HTML parser tests' $backend {
        & cargo.exe test --locked -p arboard --lib platform::windows::html::tests
    }
    Invoke-Check 'Windows image decode budget tests' $backend {
        & cargo.exe test --locked -p arboard --lib platform::windows::image_limits::tests
    }
    Invoke-Check 'Windows DIBV5 decode tests' $backend {
        & cargo.exe test --locked -p arboard --lib platform::windows::image_data::
    }
    Invoke-Check 'Windows DIB file view tests' $backend {
        & cargo.exe test --locked -p arboard --lib platform::windows::dib::tests
    }
    if ($RecordingQa) {
        Invoke-Check 'Windows A/V QA check' $backend {
            & cargo.exe check --locked --features recording-windows-av-qa --all-targets
        }
        Invoke-Check 'Windows A/V QA clippy' $backend {
            & cargo.exe clippy --locked --features recording-windows-av-qa --all-targets -- -D warnings
        }
        Invoke-Check 'Windows A/V QA tests' $backend {
            & cargo.exe test --locked --features recording-windows-av-qa
        }
        Invoke-Check 'Windows QA runtime preparation' $repository {
            $script:runtimePrepared = $null
            $preparedJson = & (Join-Path $repository 'scripts/prepare-windows-qa-runtime.ps1')
            if ($LASTEXITCODE -ne 0) { throw 'Windows QA runtime preparation failed.' }
            $script:runtimePrepared = ($preparedJson -join "`n") | ConvertFrom-Json
            Write-Host ($script:runtimePrepared | ConvertTo-Json -Compress)
        }
        Invoke-Check 'Windows QA runtime deployment contract' $repository {
            if (-not $script:runtimePrepared) { throw 'Verified runtime provenance unavailable.' }
            & node.exe scripts/verify-windows-qa-runtime.mjs `
                --manifest $script:runtimePrepared.manifestPath --config $script:runtimePrepared.configPath `
                --manifest-sha256 $script:runtimePrepared.manifestSha256 --expected-source $script:runtimePrepared.sourceSha
        }
    } else {
        Skip-Check 'Recording QA feature (request -RecordingQa to include it)'
    }
} elseif ($runLegacy) {
    Skip-Check 'Python and native Rust checks (FrontendOnly)'
    Skip-Check 'Recording QA feature (FrontendOnly)'
}

if ($runLegacy) {
    Invoke-Check 'Recording encoder benchmark syntax' $repository { & node.exe --check scripts/benchmark-recording-encoders.mjs }
    Invoke-Check 'Windows QA runtime verifier syntax' $repository { & node.exe --check scripts/verify-windows-qa-runtime.mjs }
    Invoke-Check 'Recording codec supply chain' $repository { & node.exe scripts/verify-recording-codec-supply-chain.mjs }
    Invoke-Check 'Vendored xcap patch' $repository { & node.exe scripts/verify-xcap-patch.mjs }
    Invoke-Check 'Locked frontend install' $frontend { & npm.cmd ci --prefer-offline --no-audit --no-fund }
    Invoke-Check 'HTML and Tauri boundary' $frontend { & npm.cmd run check:html }
    Invoke-Check 'IPC contract' $frontend { & npm.cmd run check:ipc }
    Invoke-Check 'Vanilla JS static checks' $frontend { & npm.cmd run lint:js }
    Invoke-Check 'TypeScript' $frontend { & npm.cmd run typecheck }
    Invoke-Check 'Frontend tests' $frontend { & npm.cmd test }
    if ($Quick) {
        Skip-Check 'Production build and real entry check (Quick)'
    } else {
        Invoke-Check 'Frontend production build' $frontend { & npm.cmd run build }
        Invoke-Check 'Built main entry' $repository { & node.exe scripts/check-built-main.mjs }
    }
    Skip-Check 'Linux GNOME, X11 and WebKit/Xvfb DOM/Canvas/layout smoke (separate Linux gate)'
}

if ($runSlint) {
    Invoke-Check 'Slint Rust format' $repository { & cargo.exe fmt -p clippy-slint -- --check }
    Invoke-Check 'Slint Rust check' $repository { & cargo.exe check --locked -p clippy-slint --all-targets }
    Invoke-Check 'Slint Rust clippy' $repository { & cargo.exe clippy --locked -p clippy-slint --all-targets -- -D warnings }
    Invoke-Check 'Slint Rust tests' $repository { & cargo.exe test --locked -p clippy-slint }
    Invoke-Check 'Slint QA profile tests' $repository { & cargo.exe test --locked -p clippy-slint --features qa-build }
    Invoke-Check 'OCR worker format' $repository { & cargo.exe fmt --manifest-path apps/ocr-worker/Cargo.toml -- --check }
    Invoke-Check 'OCR worker clippy' $repository { & cargo.exe clippy --locked --manifest-path apps/ocr-worker/Cargo.toml --target-dir target --all-targets -- -D warnings }
    Invoke-Check 'OCR worker tests' $repository { & cargo.exe test --locked --manifest-path apps/ocr-worker/Cargo.toml --target-dir target }
    $translateWorkerDir = Join-Path $repository 'apps/translate-worker'
    Invoke-Check 'Translate worker format' $repository { & cargo.exe fmt --manifest-path apps/translate-worker/Cargo.toml -- --check }
    Invoke-Check 'Translate worker clippy' $translateWorkerDir { & cargo.exe clippy --locked --target-dir ../../target --all-targets -- -D warnings }
    Invoke-Check 'Translate worker tests' $translateWorkerDir { & cargo.exe test --locked --target-dir ../../target }
    Invoke-Check 'Slint release contract tests' $repository { & node.exe --test scripts/slint-release.test.mjs }
    Invoke-Check 'Slint UI & i18n contracts' $repository { & node.exe --test scripts/check-slint-ui-contracts.test.mjs }
    Invoke-Check 'CF Translate Worker tests' $repository { & node.exe --test workers/cf-translate/test/worker.test.mjs }
    Invoke-Check 'Recording codec supply chain' $repository { & node.exe scripts/verify-recording-codec-supply-chain.mjs }
    Invoke-Check 'Vendored xcap patch' $repository { & node.exe scripts/verify-xcap-patch.mjs }
    Invoke-Check 'Slint Python script tests' $repository { & python.exe -B -m unittest discover -s scripts -p 'test_*.py' -v }
    Invoke-Check 'Slint Windows release binary build' $repository {
        & cargo.exe build --locked -p clippy-slint --bin clippy-slint --features recording-playback-native
    }
    Invoke-Check 'Slint Windows release binary PE closure' $repository {
        @'
import { readFileSync } from "node:fs";
import { CRT_FILES, inspectPe, verifyLocalRuntimeClosure } from "./scripts/verify-windows-qa-runtime.mjs";
const pe = inspectPe(readFileSync("target/debug/clippy-slint.exe"));
const crt = new Map([...CRT_FILES].map((name) => [name, { imports: [], delayImports: [] }]));
console.log("Slint Windows PE imports:", [...pe.imports, ...pe.delayImports].sort().join(", "));
console.log("Slint Windows CRT closure:", verifyLocalRuntimeClosure(pe, crt).join(", "));
'@ | & node.exe --input-type=module
    }
    Invoke-Check 'Shared A/V and WASAPI tests' $repository {
        & cargo.exe test --locked -p clippy-media --features recording-opus-webm,recording-windows-audio,recording-macos-resampling,speech-playback-native -- --test-threads=1
    }
}

Write-Host "Result: $script:passed passed, $script:failed failed, $script:skipped skipped. Scope: $scope"
Write-Host 'Skipped checks are not passes. Same-SHA native CI and actual Windows desktop QA remain separate.'
if ($partialEvidence) {
    Write-Host 'This run is partial evidence; rerun without FrontendOnly, Quick or Segment filtering for a complete gate.'
}
if ($script:failed -gt 0) { exit 1 }
exit 0
