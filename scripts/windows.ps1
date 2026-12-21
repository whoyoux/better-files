$ErrorActionPreference = 'Stop'
$version = (Get-Content Cargo.toml | Select-String '^version = "([^"]+)"').Matches.Groups[1].Value
if ($env:GITHUB_REF_TYPE -eq 'tag' -and $env:GITHUB_REF_NAME -ne "v$version") { throw 'Tag/version mismatch' }
$dir = New-Item -ItemType Directory -Path "target/stage-$([guid]::NewGuid())"
Copy-Item target/release/better-files.exe $dir
vpk --skip-updates pack --packId dev.whxx.betterfiles --packVersion $version --packTitle 'Better Files' --packAuthors whoyoux --mainExe better-files.exe --packDir $dir.FullName --channel win-x64 --delta None --noPortable --shortcuts StartMenuRoot --outputDir dist
if ($LASTEXITCODE -ne 0) { throw 'Windows packaging failed' }
if (!(Test-Path dist/dev.whxx.betterfiles-win-x64-Setup.exe)) { throw 'Missing Setup.exe' }
