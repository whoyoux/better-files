$ErrorActionPreference = 'Stop'
$version = (Get-Content Cargo.toml | Select-String '^version = "([^"]+)"').Matches.Groups[1].Value
if ($env:GITHUB_REF_TYPE -eq 'tag' -and $env:GITHUB_REF_NAME -ne "v$version") { throw 'Tag/version mismatch' }
$dir = New-Item -ItemType Directory -Path "target/stage-$([guid]::NewGuid())"
Copy-Item target/release/better-files.exe, target/ffmpeg/ffmpeg.exe $dir
# GPUI loads resource 1 from the application exe. Check it before packaging.
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class AppIcon {
    [DllImport("kernel32", CharSet = CharSet.Unicode)]
    public static extern IntPtr LoadLibraryEx(string path, IntPtr file, uint flags);
    [DllImport("user32", CharSet = CharSet.Unicode)]
    public static extern IntPtr LoadImage(IntPtr module, IntPtr id, uint type, int w, int h, uint flags);
}
'@
$exe = Join-Path $dir.FullName 'better-files.exe'
$module = [AppIcon]::LoadLibraryEx($exe, [IntPtr]::Zero, 2)
if ($module -eq [IntPtr]::Zero -or [AppIcon]::LoadImage($module, [IntPtr]1, 1, 0, 0, 0x8040) -eq [IntPtr]::Zero) {
    throw 'Missing Windows taskbar icon (resource 1)'
}
vpk --skip-updates pack --icon assets/better-files.ico --packId dev.whxx.betterfiles --packVersion $version --packTitle 'Better Files' --packAuthors whoyoux --mainExe better-files.exe --packDir $dir.FullName --channel win-x64 --delta None --noPortable --shortcuts StartMenuRoot --outputDir dist
if ($LASTEXITCODE -ne 0) { throw 'Windows packaging failed' }
if (!(Test-Path dist/dev.whxx.betterfiles-win-x64-Setup.exe)) { throw 'Missing Setup.exe' }
