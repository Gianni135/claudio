# Installs claudio for Windows: copies claudio_win.py to ~\.local\share\claudio, writes
# ~\.local\bin\claudio.cmd (cmd.exe and other shells) and adds a claudio function to your
# PowerShell profiles (skips the cmd.exe hop). Run it again to update; -NoBypass leaves out
# --dangerously-skip-permissions.
param([switch]$NoBypass)
$ErrorActionPreference = 'Stop'

$py = (Get-Command python -ErrorAction SilentlyContinue).Source
if (-not $py -or $py -like '*\WindowsApps\*') { throw 'Python 3 not found on PATH: install it from python.org first.' }
if (-not (Get-Command claude -ErrorAction SilentlyContinue)) { Write-Warning 'claude is not on PATH: install Claude Code first.' }

$dest = Join-Path $HOME '.local\share\claudio'
New-Item -ItemType Directory -Force $dest | Out-Null
Copy-Item (Join-Path $PSScriptRoot 'claudio_win.py') $dest -Force
$script = Join-Path $dest 'claudio_win.py'
$flags = if ($NoBypass) { '' } else { ' --dangerously-skip-permissions' }

# claudio.cmd
$bin = Join-Path $HOME '.local\bin'
New-Item -ItemType Directory -Force $bin | Out-Null
[IO.File]::WriteAllText((Join-Path $bin 'claudio.cmd'), "@`"$py`" -I -S `"$script`"$flags %*`r`n")
if (($env:PATH -split ';') -notcontains $bin) { Write-Warning "$bin is not on PATH: add it to use claudio from cmd.exe." }

# PowerShell function, in every profile that exists (and the current one)
$block = "# >>> claudio >>>`r`nfunction claudio { & '$py' -I -S '$script'$flags @args }`r`n# <<< claudio <<<`r`n"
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
