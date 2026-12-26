[CmdletBinding()]
param(
    [string] $OutputDirectory = (Join-Path $PSScriptRoot '../dist')
)

$ErrorActionPreference = 'Stop'
$workspaceRoot = Split-Path -Parent $PSScriptRoot
$target = 'x86_64-pc-windows-msvc'
$outputPath = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputDirectory)
$previousRustFlags = $env:CARGO_ENCODED_RUSTFLAGS

function Get-BuildDependencies($Metadata, [string] $RootPackageId) {
    $packages = @{}
    foreach ($package in $Metadata.packages) {
        $packages[$package.id] = $package
    }

    $nodes = @{}
    foreach ($node in $Metadata.resolve.nodes) {
        $nodes[$node.id] = $node
    }

    $visited = [System.Collections.Generic.HashSet[string]]::new()
    $pending = [System.Collections.Generic.Queue[string]]::new()
    $pending.Enqueue($RootPackageId)

    while ($pending.Count -gt 0) {
        $packageId = $pending.Dequeue()
        if (-not $visited.Add($packageId)) {
            continue
        }

        $package = $packages[$packageId]
        if ($package.source) {
            $package
        }

        foreach ($dependency in $nodes[$packageId].deps) {
            if ($dependency.dep_kinds | Where-Object { $_.kind -ne 'dev' }) {
                $pending.Enqueue($dependency.pkg)
            }
        }
    }
}

function Write-LicenseNotices($Packages, [string] $Path) {
    $lines = foreach ($package in $Packages | Sort-Object name, version) {
        "===== $($package.name) $($package.version) ====="
        "Declared license: $($package.license)"

        $packageRoot = Split-Path -Parent $package.manifest_path
        $noticeFiles = Get-ChildItem -LiteralPath $packageRoot -Recurse -File |
            Where-Object { $_.Name -match '^(LICEN[CS]E|COPYING|NOTICE|COPYRIGHT|UNLICENSE)([._-].*)?$' } |
            ForEach-Object FullName

        if ($package.license_file) {
            $noticeFiles = @($noticeFiles) + (Join-Path $packageRoot $package.license_file)
        }

        foreach ($file in $noticeFiles | Sort-Object -Unique) {
            ''
            $file.Substring($packageRoot.Length + 1)
            Get-Content -LiteralPath $file -Encoding UTF8 -Raw
        }
        ''
    }

    $lines | Set-Content -LiteralPath $Path -Encoding UTF8
}

Push-Location -LiteralPath $workspaceRoot
try {
    $sysroot = rustc --print sysroot
    if ($LASTEXITCODE -ne 0) {
        throw 'Rust could not locate its toolchain.'
    }

    $cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
    $rustFlags = if ($previousRustFlags) {
        $previousRustFlags
    } else {
        $env:RUSTFLAGS -split '\s+' | Where-Object { $_ }
    }
    $env:CARGO_ENCODED_RUSTFLAGS = (@($rustFlags) + @(
        "--remap-path-prefix=$workspaceRoot=."
        "--remap-path-prefix=$cargoHome=cargo"
        "--remap-path-prefix=$sysroot=rust"
    )) -join [char]31

    cargo build --release --locked --target $target -p squo-cli -p squo-runtime
    if ($LASTEXITCODE -ne 0) {
        throw 'The Windows CLI build failed.'
    }

    $metadataJson = cargo metadata --format-version 1 --locked --filter-platform $target
    if ($LASTEXITCODE -ne 0) {
        throw 'Cargo could not list the Windows build dependencies.'
    }

    $metadata = $metadataJson | ConvertFrom-Json
    $cli = $metadata.packages | Where-Object { $_.name -eq 'squo-cli' -and $_.id -in $metadata.workspace_members }
    $dependencies = Get-BuildDependencies $metadata $cli.id
    $releaseDirectory = Join-Path $metadata.target_directory "$target/release"
    $stagingDirectory = Join-Path $metadata.target_directory "cli-package-$([guid]::NewGuid())"
    New-Item -ItemType Directory -Path $stagingDirectory, $outputPath -Force | Out-Null

    $noticePath = Join-Path $stagingDirectory 'THIRD_PARTY_LICENSES.txt'
    $archiveName = "squo-cli-v$($cli.version)-windows-x64.zip"
    $stagedArchive = Join-Path $stagingDirectory $archiveName
    $publishedArchive = Join-Path $outputPath $archiveName

    try {
        Write-LicenseNotices $dependencies $noticePath
        $files = @(
            (Join-Path $releaseDirectory 'squo.exe')
            (Join-Path $releaseDirectory 'squo-worker.exe')
            (Join-Path $workspaceRoot 'crates/squo-cli/README.md')
            (Join-Path $workspaceRoot 'LICENSE')
            (Join-Path $workspaceRoot 'THIRD_PARTY_NOTICES.md')
            $noticePath
        )
        Compress-Archive -LiteralPath $files -DestinationPath $stagedArchive
        Move-Item -LiteralPath $stagedArchive -Destination $publishedArchive -Force
        Get-Item -LiteralPath $publishedArchive
    } finally {
        Remove-Item -LiteralPath $noticePath, $stagedArchive -ErrorAction SilentlyContinue
        Remove-Item -LiteralPath $stagingDirectory
    }
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $previousRustFlags
    Pop-Location
}
