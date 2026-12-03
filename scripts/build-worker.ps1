# Builds the Worker into src/adapters/platform/cloudflare/worker/build/worker/.
#
# worker-build and wasm-bindgen-cli do not install on this Windows machine
# (their dependencies need dlltool with an assembler), so this script does
# what worker-build's legacy path does:
#   1. cargo build of the worker crate for wasm32-unknown-unknown
#   2. wasm-bindgen, bundler target, through tools/wbg (wasm-bindgen-cli-support)
#   3. a shim.mjs that instantiates the wasm and exports the Worker entry
#      point (fetch, and scheduled for the cron sweep) and the Durable
#      Object class
# wrangler then bundles shim.mjs itself. On Linux, worker-build does the same.
#
# Usage: build-worker.ps1 [-Features "break_x"] [-Profile release|guard] [-LogFile path]
# A break_ feature builds only with KB_GUARD_REMOVAL=1 (see worker/build.rs).
param(
    [string]$Features = "",
    [ValidateSet('release', 'guard')][string]$Profile = 'release',
    [string]$LogFile = ""
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$crate = Join-Path $repo 'src\adapters\platform\cloudflare'
$worker = Join-Path $crate 'worker'
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
if (-not $LogFile) { $LogFile = Join-Path $repo 'logs\build-worker.log' }
New-Item -ItemType Directory -Force (Split-Path $LogFile) | Out-Null

function Invoke-Logged([string]$what, [scriptblock]$cmd) {
    "== $what" | Out-File -Append -Encoding utf8 $LogFile
    $ErrorActionPreference = 'Continue'
    & $cmd *>&1 | Out-File -Append -Encoding utf8 $LogFile
    $code = $LASTEXITCODE
    $ErrorActionPreference = 'Stop'
    if ($code -ne 0) { throw "$what failed with exit code $code (see $LogFile)" }
}

"build started $(Get-Date -Format o) features='$Features' profile=$Profile" | Out-File -Encoding utf8 $LogFile

# Start clean: a failed build must leave no old Worker behind.
$out = Join-Path $worker 'build'
if (Test-Path $out) { Remove-Item -Recurse -Force $out }

# 1. The wasm-bindgen tool, once.
$wbgDir = Join-Path $crate 'tools\wbg'
$wbg = Join-Path $wbgDir 'target\release\wbg.exe'
if (-not (Test-Path $wbg)) {
    Push-Location $wbgDir
    try { Invoke-Logged 'build tools/wbg' { cargo build --release --locked } } finally { Pop-Location }
}

# 2. The Worker, with the commit it was built from as the build marker.
$commit = (& git -C $repo rev-parse --short HEAD 2>$null)
if (-not $commit) { $commit = 'unknown' }
$env:KB_BUILD_COMMIT = $commit
Push-Location $repo
try {
    $cargoArgs = @('build', '--locked', '--target', 'wasm32-unknown-unknown', '--manifest-path', (Join-Path $worker 'Cargo.toml'), '--profile', $Profile)
    if ($Features) { $cargoArgs += @('--features', $Features) }
    Invoke-Logged "cargo $($cargoArgs -join ' ')" { cargo @cargoArgs }
} finally { Pop-Location; Remove-Item Env:\KB_BUILD_COMMIT -ErrorAction SilentlyContinue }

$wasm = Join-Path $worker "target\wasm32-unknown-unknown\$Profile\kb_template_worker.wasm"
New-Item -ItemType Directory -Force (Join-Path $out 'worker') | Out-Null
Invoke-Logged 'wasm-bindgen (tools/wbg)' { & $wbg $wasm $out }

# 3. Lay out build/worker/ like worker-build's legacy path.
Move-Item (Join-Path $out 'index_bg.wasm') (Join-Path $out 'worker\index.wasm')
Move-Item (Join-Path $out 'index_bg.js') (Join-Path $out 'worker\index_bg.js')
if (Test-Path (Join-Path $out 'index.js')) { Remove-Item (Join-Path $out 'index.js') }
$snipImports = ''
$snipWasm = ''
$snipDir = Join-Path $out 'snippets'
if (Test-Path $snipDir) {
    Move-Item $snipDir (Join-Path $out 'worker\snippets')
    $i = 0
    Get-ChildItem (Join-Path $out 'worker\snippets') -Recurse -File | ForEach-Object {
        $rel = './snippets/' + ($_.FullName.Substring((Join-Path $out 'worker\snippets').Length + 1) -replace '\\', '/')
        $snipImports += "import * as snippets_$i from `"$rel`";`n"
        $snipWasm += "`"$rel`": snippets_$i,`n"
        $i++
    }
}
$shim = @"
import * as imports from "./index_bg.js";
export * from "./index_bg.js";
import wasmModule from "./index.wasm";
import { WorkerEntrypoint } from "cloudflare:workers";
$snipImports
const instance = new WebAssembly.Instance(wasmModule, {
  "./index_bg.js": imports,
  $snipWasm
});
imports.__wbg_set_wasm(instance.exports);
instance.exports.__wbindgen_start?.();

export default class Entrypoint extends WorkerEntrypoint {
  async fetch(request) {
    return await imports.fetch(request, this.env, this.ctx);
  }

  async scheduled(event) {
    return await imports.scheduled(event, this.env, this.ctx);
  }
}
"@
Set-Content -Encoding utf8 -Path (Join-Path $out 'worker\shim.mjs') -Value $shim
"build finished $(Get-Date -Format o)" | Out-File -Append -Encoding utf8 $LogFile
