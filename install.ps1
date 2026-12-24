# Installs ork (https://github.com/ivanwe2/orkestr8R) for you alone, without admin rights:
#
#   irm https://raw.githubusercontent.com/ivanwe2/orkestr8R/main/install.ps1 | iex
#
# It asks GitHub for the latest release, downloads the file for Windows, checks it against GitHub's SHA-256, puts
# ork.exe in %LOCALAPPDATA%\Programs\ork and adds that folder to your own PATH. It changes nothing else.
# Later: `ork update`.
#
#   $env:ORK_INSTALL_DIR = 'D:\tools'   put it there instead
#   $env:ORK_VERSION = 'v0.9.0'         that release instead of the latest
#   $env:GITHUB_TOKEN = '...'           ask GitHub with it (without one it answers 60 times an hour per network)
& {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue' # with its progress bar, Windows PowerShell downloads many times slower
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

    $file = 'ork-x86_64-windows.zip'
    $which = if ($env:ORK_VERSION) { 'tags/v' + $env:ORK_VERSION.TrimStart('v') } else { 'latest' }
    $headers = if ($env:GITHUB_TOKEN) { @{ Authorization = "Bearer $env:GITHUB_TOKEN" } } else { @{} }
    try {
        $release = Invoke-RestMethod "https://api.github.com/repos/ivanwe2/orkestr8R/releases/$which" -Headers $headers
    } catch {
        throw "ork wasn't installed: GitHub didn't give the release ($which): $($_.Exception.Message) " +
            'A 403 or 429 means that your network has asked too often: try again in an hour, or download ' +
            "$file from https://github.com/ivanwe2/orkestr8R/releases"
    }
    $tag = $release.tag_name
    $digest = ($release.assets | Where-Object { $_.name -eq $file }).digest
    if (-not $digest) { throw "ork wasn't installed: release $tag has no $file, or no checksum for it" }

    $dir = if ($env:ORK_INSTALL_DIR) { $env:ORK_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA 'Programs\ork' }
    $work = Join-Path $dir ".ork-install-$PID"
    New-Item -ItemType Directory -Force $work | Out-Null
    try {
        Write-Host "downloading ork $($tag.TrimStart('v')) ($file)"
        $zip = Join-Path $work $file
        Invoke-WebRequest -UseBasicParsing "https://github.com/ivanwe2/orkestr8R/releases/download/$tag/$file" -OutFile $zip
        $got = 'sha256:' + (Get-FileHash $zip -Algorithm SHA256).Hash
        if ($got -ne $digest) { throw "ork wasn't installed: $file doesn't match its checksum (got $got, GitHub says $digest)" }
        Expand-Archive $zip $work
        $said = & (Join-Path $work 'ork.exe') --version
        if ($said -ne "ork $($tag.TrimStart('v'))") { throw "ork wasn't installed: the new file says it's '$said', not $tag" }

        # A running ork.exe can't be overwritten, but it can be renamed. ork deletes the old one when it next starts.
        $exe = Join-Path $dir 'ork.exe'
        if (Test-Path $exe) {
            $old = "$exe.old"
            Remove-Item $old -Force -ErrorAction SilentlyContinue
            if (Test-Path $old) { $old += "-$PID" } # one from last time that is still running
            Move-Item $exe $old
        }
        Move-Item (Join-Path $work 'ork.exe') $exe
        Write-Host "$said is in $dir"
    } finally {
        Remove-Item $work -Recurse -Force -ErrorAction SilentlyContinue
    }

    # Your own PATH, read and written as it stands there: %NAMES% in it stay as they are.
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $true)
    $path = [string]$key.GetValue('Path', '', 'DoNotExpandEnvironmentNames')
    if (($path -split ';') -notcontains $dir) {
        $new = if ($path) { $path.TrimEnd(';') + ';' + $dir } else { $dir }
        $key.SetValue('Path', $new, 'ExpandString')
        [Environment]::SetEnvironmentVariable('ORK_INSTALL_DONE', $null, 'User') # sets nothing; tells Windows that something changed
        Write-Host 'It is on your PATH now. Terminals that are already open do not know that yet; this one does.'
    }
    $key.Close()
    if (($env:Path -split ';') -notcontains $dir) { $env:Path += ";$dir" }
    $first = (Get-Command ork -CommandType Application | Select-Object -First 1).Source
    if ($first -ne $exe) { Write-Host "But 'ork' still starts $first, which comes first on your PATH. Remove that one if this should replace it." }
    Write-Host 'Next: https://github.com/ivanwe2/orkestr8R#start-here (step 2)'
}
