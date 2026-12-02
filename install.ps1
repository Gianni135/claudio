# Installs claudio for Windows: puts claudio.exe in ~\.local\share\claudio, writes ~\.local\bin\claudio.cmd
# (cmd.exe and other shells) and adds a claudio function to your PowerShell profiles.
# The binary comes from the latest GitHub release; -Build compiles it with cargo instead (from a clone).
# Run it again to update; -NoBypass leaves out --dangerously-skip-permissions.
param([switch]$NoBypass, [switch]$Build)
$ErrorActionPreference = 'Stop'

if (-not (Get-Command claude -ErrorAction SilentlyContinue)) { Write-Warning 'claude is not on PATH: install Claude Code first.' }

$dest = Join-Path $HOME '.local\share\claudio'
New-Item -ItemType Directory -Force $dest | Out-Null
$exe = Join-Path $dest 'claudio.exe'
$new = "$exe.new"
$got = $false
if (-not $Build) {
    try {
        $url = 'https://github.com/Gianni135/claudio/releases/latest/download/claudio-x86_64-windows.exe'
        Invoke-WebRequest -UseBasicParsing $url -OutFile $new
        $got = $true
    } catch { Write-Warning "Download failed ($($_.Exception.Message)): building from source instead." }
}
if (-not $got) {
    if (-not (Test-Path (Join-Path $PSScriptRoot 'Cargo.toml')) -or -not (Get-Command cargo -ErrorAction SilentlyContinue)) {
        throw 'No release binary: install Rust (https://rustup.rs) and run install.ps1 from a clone.'
    }
    Push-Location $PSScriptRoot
    try { cargo build --release --quiet; if ($LASTEXITCODE) { throw 'cargo build failed' } } finally { Pop-Location }
    Copy-Item (Join-Path $PSScriptRoot 'target\release\claudio.exe') $new -Force
}
Move-Item $new $exe -Force
Remove-Item (Join-Path $dest 'claudio_win.py') -ErrorAction SilentlyContinue  # the old Python version
$flags = if ($NoBypass) { '' } else { ' --dangerously-skip-permissions' }

# claudio.cmd
$bin = Join-Path $HOME '.local\bin'
New-Item -ItemType Directory -Force $bin | Out-Null
[IO.File]::WriteAllText((Join-Path $bin 'claudio.cmd'), "@`"$exe`"$flags %*`r`n")
if (($env:PATH -split ';') -notcontains $bin) { Write-Warning "$bin is not on PATH: add it to use claudio from cmd.exe." }

# PowerShell function, in every profile that exists (and the current one)
$block = "# >>> claudio >>>`r`nfunction claudio { & '$exe'$flags @args }`r`n# <<< claudio <<<`r`n"
$docs = [Environment]::GetFolderPath('MyDocuments')
$profiles = @($PROFILE.CurrentUserCurrentHost,
              (Join-Path $docs 'WindowsPowerShell\Microsoft.PowerShell_profile.ps1'),
              (Join-Path $docs 'PowerShell\Microsoft.PowerShell_profile.ps1')) | Select-Object -Unique
foreach ($p in $profiles) {
    if (-not (Test-Path $p) -and $p -ne $PROFILE.CurrentUserCurrentHost) { continue }
    $text = if (Test-Path $p) { [IO.File]::ReadAllText($p) } else { New-Item -ItemType File -Force $p | Out-Null; '' }
    $text = [regex]::Replace($text, '(?s)# >>> claudio >>>.*?# <<< claudio <<<\r?\n?', '')
    if ($text -and -not $text.EndsWith("`n")) { $text += "`r`n" }
    [IO.File]::WriteAllText($p, $text + $block, (New-Object Text.UTF8Encoding $true))
    Write-Host "claudio function added to $p"
}
Write-Host "Installed. Open a new terminal (or run: . `$PROFILE) and type claudio."
