# 构建并打包全部默认扩展（Windows PowerShell 版，等价于 build-extensions.sh）。
#
# 用法：
#   .\scripts\build-extensions.ps1                      构建全部扩展
#   .\scripts\build-extensions.ps1 search-pansou        只构建指定扩展（可多个）
#   .\scripts\build-extensions.ps1 search-pansou transfer-quark
#
# 产物：dist\extensions\<name>\{manifest.yaml,<name>.wasm,.guyu-published}
# 依赖：rustup target add wasm32-unknown-unknown
#       cargo install wasm-tools（安装后重开终端，确保 %USERPROFILE%\.cargo\bin 在 PATH）
#
# 扩展以 wasm32-unknown-unknown 编译（不依赖 WASI），再用 wasm-tools 打包成组件。
# 若带 WASI 适配器导出，宿主（wasmtime 51）实例化会因 get-environment 类型不匹配失败。

[CmdletBinding()]
param(
    [Parameter(ValueFromRemainingArguments = $true)]
    [string[]] $Names
)

$ErrorActionPreference = 'Stop'
$Root = Split-Path -Parent $PSScriptRoot
$MarkerName = '.guyu-published'

if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    throw '找不到 cargo：先安装 Rust 工具链（https://rustup.rs）'
}
if (-not (Get-Command wasm-tools -ErrorAction SilentlyContinue)) {
    throw '缺少 wasm-tools：cargo install wasm-tools，然后重开终端'
}

if (-not $Names -or $Names.Count -eq 0) {
    $Names = Get-ChildItem -Path (Join-Path $Root 'extensions') -Directory |
        Where-Object { Test-Path (Join-Path $_.FullName 'Cargo.toml') } |
        Select-Object -ExpandProperty Name
}

Push-Location $Root
try {
    foreach ($name in $Names) {
        $extensionDir = Join-Path $Root (Join-Path 'extensions' $name)
        if (-not (Test-Path (Join-Path $extensionDir 'Cargo.toml'))) {
            Write-Warning "跳过 $name：extensions\$name 不是扩展工程"
            continue
        }

        $crate = "guyu-$name"
        $out = Join-Path $Root (Join-Path 'dist\extensions' $name)
        $binaryName = ($crate -replace '-', '_') + '.wasm'
        $binary = Join-Path $Root (Join-Path 'target\wasm32-unknown-unknown\release' $binaryName)
        $wasmOut = Join-Path $out "$name.wasm"

        Write-Host "== 构建扩展 $name"
        cargo build --release --target wasm32-unknown-unknown -p $crate
        if ($LASTEXITCODE -ne 0) { throw "构建 $name 失败（cargo 退出码 $LASTEXITCODE）" }
        if (-not (Test-Path $binary)) { throw "找不到构建产物：$binary" }

        New-Item -ItemType Directory -Force -Path $out | Out-Null
        Copy-Item (Join-Path $extensionDir 'manifest.yaml') (Join-Path $out 'manifest.yaml') -Force

        wasm-tools component new $binary -o $wasmOut
        if ($LASTEXITCODE -ne 0) { throw "打包 $name 失败（wasm-tools 退出码 $LASTEXITCODE）" }

        wasm-tools validate --features all $wasmOut
        if ($LASTEXITCODE -ne 0) { throw "校验 $name 失败（wasm-tools 退出码 $LASTEXITCODE）" }

        # 完整包写完后最后写发布标记：宿主开发监听只认这个标记，不监听正在被覆盖的
        # manifest.yaml 和 .wasm，避免读到半成品。用 WriteAllText 保证 UTF-8 无 BOM。
        $manifestSha = (Get-FileHash (Join-Path $out 'manifest.yaml') -Algorithm SHA256).Hash.ToLowerInvariant()
        $wasmSha = (Get-FileHash $wasmOut -Algorithm SHA256).Hash.ToLowerInvariant()
        $marker = "{`"manifest_sha256`":`"$manifestSha`",`"wasm_sha256`":`"$wasmSha`"}`n"
        $tmp = Join-Path $out ($MarkerName + '.tmp')
        [System.IO.File]::WriteAllText($tmp, $marker)
        Move-Item -Force $tmp (Join-Path $out $MarkerName)

        Write-Host "   已安装 $wasmOut"
    }
}
finally {
    Pop-Location
}

Write-Host '完成。运行 cargo run -p guyu-cli -- doctor 自检。'
