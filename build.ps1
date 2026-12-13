# Builds release\Vector.exe (portable) and release\Vector-Setup.exe (the same program, started as the installer).
$ErrorActionPreference = 'Stop'
$sep = [char]0x1f
# The C runtime goes inside, and folder names from this PC stay out of the program.
$env:CARGO_ENCODED_RUSTFLAGS = @('-C', 'target-feature=+crt-static', "--remap-path-prefix=$env:USERPROFILE=~", "--remap-path-prefix=$PSScriptRoot=vector") -join $sep
$env:CARGO_TARGET_DIR = "$PSScriptRoot\target-release"
cargo build -p vector --release
if ($LASTEXITCODE) { exit $LASTEXITCODE }
New-Item -ItemType Directory -Force "$PSScriptRoot\release" | Out-Null
Copy-Item "$env:CARGO_TARGET_DIR\release\Vector.exe" "$PSScriptRoot\release\Vector.exe"
Copy-Item "$env:CARGO_TARGET_DIR\release\Vector.exe" "$PSScriptRoot\release\Vector-Setup.exe"
