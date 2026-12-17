[CmdletBinding()]
param([switch]$Test)

$ErrorActionPreference = 'Stop'
$originalPath = $env:Path
$originalHome = $env:CARGO_HOME
$originalFlags = $env:CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS
Push-Location -LiteralPath $PSScriptRoot
try {
    $tools = Join-Path $PSScriptRoot '.tools\portable'
    $flags = @('--release', '--locked')
    if (Test-Path -LiteralPath "$tools\bin\cargo.exe") {
        # The local GNU toolchain uses LLVM for both raw-dylib imports and linking.
        $bin = "$tools\lib\rustlib\x86_64-pc-windows-gnu\bin"
        $env:Path = "$bin;$tools\bin;$bin\self-contained;$originalPath"
        $env:CARGO_HOME = Join-Path $PSScriptRoot '.tools\offline'
        $env:CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS = '-C linker=rust-lld.exe -C linker-flavor=ld.lld'
        $flags += '--offline'
    }
    if ($Test) {
        cargo test @flags
        if ($LASTEXITCODE -ne 0) { throw 'Tests failed.' }
    }
    cargo build @flags
    if ($LASTEXITCODE -ne 0) { throw 'Build failed.' }
    New-Item -ItemType Directory -Path 'dist' -Force | Out-Null
    Copy-Item -LiteralPath 'target\release\swiftpane.exe' -Destination 'dist\SwiftPane.exe' -Force
    Get-Item -LiteralPath 'dist\SwiftPane.exe' | Select-Object FullName, Length
} finally {
    Pop-Location
    $env:Path = $originalPath
    $env:CARGO_HOME = $originalHome
    $env:CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS = $originalFlags
}
