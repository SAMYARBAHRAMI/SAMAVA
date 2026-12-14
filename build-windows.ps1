# Build Samava.exe on Windows (requires Rust from https://rustup.rs).
$ErrorActionPreference = "Stop"
# Static CRT, same as CI, so the exe needs no VC++ redistributable.
$env:RUSTFLAGS = "-C target-feature=+crt-static"
cargo build --release --locked
Write-Host "Built: .\target\release\Samava.exe"
