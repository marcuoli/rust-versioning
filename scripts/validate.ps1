param(
    [string]$ProjectRoot = 'V:\Development\rust-versioning',
    [switch]$AllowDirty,
    [switch]$ConsumerProof,
    [string]$GoReference,
    [string]$GoExecutable,
    [switch]$AdvisoryCheck
)
$ErrorActionPreference = 'Stop'
if ([bool]$GoReference -ne [bool]$GoExecutable) { throw 'Supply both the owned Go reference and an already-installed Go executable.' }
$checkout = Split-Path $PSScriptRoot -Parent
$logs = Join-Path $ProjectRoot ('artifacts\logs\validation-' + [DateTime]::UtcNow.ToString('yyyyMMddTHHmmssZ'))
$scratch = Join-Path $ProjectRoot 'tmp\issue-1'
$changes = @{
    RUSTUP_HOME = 'V:\Development\tools\rust\rustup'
    RUSTUP_TOOLCHAIN = '1.99.1-x86_64-pc-windows-msvc'
    CARGO_HOME = Join-Path $ProjectRoot 'caches\cargo'
    CARGO_TARGET_DIR = Join-Path $ProjectRoot 'artifacts\build'
    TEMP = $scratch
    TMP = $scratch
    TMPDIR = $scratch
    GOTMPDIR = Join-Path $scratch 'go-build'
    GOCACHE = Join-Path $ProjectRoot 'caches\go-build'
    GOMODCACHE = Join-Path $ProjectRoot 'caches\go-modules'
    GOPATH = Join-Path $ProjectRoot 'caches\go'
    GOTOOLCHAIN = 'local'
    GO_VERSIONING_REFERENCE = $GoReference
    GO_VERSIONING_GO = $GoExecutable
    APP_VERSION = $null
    APP_COMMIT = $null
    APP_BUILD_TIME = $null
    APP_BUILD_NUMBER = $null
    APP_BUILD_COUNTER_ID = $null
    PATH = 'V:\Development\tools\rust\cargo\bin;V:\Development\tools\rust\rustup\toolchains\1.99.1-x86_64-pc-windows-msvc\bin;' + $env:PATH
}
$saved = @{}
New-Item -ItemType Directory -Path $logs,$scratch,$changes.GOTMPDIR,$changes.CARGO_HOME,$changes.CARGO_TARGET_DIR,$changes.GOCACHE,$changes.GOMODCACHE,$changes.GOPATH -Force | Out-Null
try {
    foreach ($key in $changes.Keys) {
        $saved[$key] = [Environment]::GetEnvironmentVariable($key,'Process')
        [Environment]::SetEnvironmentVariable($key,$changes[$key],'Process')
    }
    Push-Location $checkout
    try {
        $compiler = (& rustc -Vv | Out-String).Trim()
        if ($LASTEXITCODE -or $compiler -notmatch '^rustc 1\.99\.1 ' -or -not $compiler.Contains('host: x86_64-pc-windows-msvc')) { throw 'Unexpected compiler/host; this script qualifies the pinned Windows toolchain.' }
        $compiler | Set-Content -LiteralPath (Join-Path $logs 'compiler.log')
        $steps = [ordered]@{
            fmt = @('fmt','--all','--','--check')
            clippy = @('clippy','--workspace','--all-targets','--all-features','--locked','--','-D','warnings')
            default_tests = @('test','--workspace','--locked')
            tool_tests = @('test','--workspace','--all-features','--locked')
        }
        if ($ConsumerProof) { $steps['consumer_proof'] = @('test','--locked','--test','metadata_consumer','--','--ignored','--exact','metadata_is_captured_in_each_consumer_and_ignores_runtime_environment') }
        if ($GoReference) {
            $version = (& $GoExecutable version | Out-String).Trim()
            if ($LASTEXITCODE -or $version -notmatch 'go1\.27\.3 ') { throw 'Use the installed Go1.27.3 compiler; no automatic toolchain download is allowed.' }
            $referenceHead = (& git -C $GoReference rev-parse HEAD | Out-String).Trim()
            if ($LASTEXITCODE) { throw 'Cannot inspect owned Go reference.' }
            $referenceDirty = (& git -C $GoReference status --porcelain | Out-String).Trim()
            if ($LASTEXITCODE -or $referenceDirty) { throw 'Owned Go reference must be a verified clean source.' }
            @($version,$referenceHead) | Set-Content -LiteralPath (Join-Path $logs 'go-reference.log')
            $steps['go_interop'] = @('test','--features','build-tools','--locked','--test','counter','--','--ignored','--exact','actual_go_rust_go_wire_compatibility')
        }
        $package = @('package','--locked','--all-features')
        if ($AllowDirty) { $package += '--allow-dirty' }
        $steps['package'] = $package
        $results = @()
        foreach ($step in $steps.GetEnumerator()) {
            $log = Join-Path $logs ($step.Key + '.log')
            & cargo @($step.Value) *> $log
            $code = $LASTEXITCODE
            $results += [pscustomobject]@{Check=$step.Key;Exit=$code;Log=$log}
            $results | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $logs 'results.json')
            if ($code) { Get-Content -LiteralPath $log -Tail 45; throw ($step.Key + ' failed; evidence: ' + $logs) }
            Write-Output ($step.Key + ': passed')
        }
        $metadataText = (& cargo metadata --all-features --locked --format-version 1 --filter-platform x86_64-pc-windows-msvc | Out-String)
        if ($LASTEXITCODE) { throw 'Dependency metadata inspection failed.' }
        $metadataText | Set-Content -LiteralPath (Join-Path $logs 'dependencies.json')
        if ($AdvisoryCheck) {
            $metadata = $metadataText | ConvertFrom-Json
            $packages = @($metadata.packages | Where-Object source -eq 'registry+https://github.com/rust-lang/crates.io-index')
            $queries = @($packages | ForEach-Object { @{package=@{name=$_.name;ecosystem='crates.io'};version=$_.version} })
            $response = Invoke-RestMethod -Method Post -Uri https://api.osv.dev/v1/querybatch -ContentType application/json -Body (@{queries=$queries}|ConvertTo-Json -Depth 6) -TimeoutSec 30
            if (@($response.results).Count -ne $packages.Count) { throw 'Incomplete advisory response.' }
            $rows = @(for($i=0;$i -lt $packages.Count;$i++){[pscustomobject]@{Name=$packages[$i].name;Version=$packages[$i].version;Advisories=@($response.results[$i].vulns | Where-Object {$_} | ForEach-Object id)}})
            $rows | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath (Join-Path $logs 'advisories.json')
            $findings = @($rows | Where-Object {$_.Advisories.Count -gt 0})
            Write-Output ('OSV exact versions: ' + $packages.Count + ' public packages; ' + $findings.Count + ' matched packages')
            if ($findings.Count) { throw 'Version-matched advisories require review before delivery.' }
        }
        Write-Output ('Validation evidence: ' + $logs)
    } finally { Pop-Location }
} finally {
    foreach ($key in $saved.Keys) { [Environment]::SetEnvironmentVariable($key,$saved[$key],'Process') }
}
