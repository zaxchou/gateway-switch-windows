param([ValidateSet('release','debug')][string]$ProfileName = 'release')
$ErrorActionPreference = 'Stop'
Push-Location $PSScriptRoot
try {
    $options = @('build','--locked')
    if ($ProfileName -eq 'release') { $options += '--release' }
    & cargo @options
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
} finally {
    Pop-Location
}
