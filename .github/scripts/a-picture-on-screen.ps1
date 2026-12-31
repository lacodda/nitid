# The programs as they go out, asked to put a picture on the screen.
#
# The tests do this with a build of their own. What goes out is linked anew,
# with everything in one piece, and how a program finds Windows' libraries is
# decided there (ADR 0063): one that opens no window can be told by nothing
# short of opening one.
param([Parameter(Mandatory)] [string] $Programs)

$ErrorActionPreference = "Stop"
$picture = (Resolve-Path (Join-Path $PSScriptRoot "..\..\assets\logo-512.png")).Path

$scratch = Join-Path ([IO.Path]::GetTempPath()) "nitid-picture-$PID"
New-Item -ItemType Directory $scratch | Out-Null
$kept = $env:APPDATA, $env:LOCALAPPDATA
$programs = (Resolve-Path $Programs).Path
try {
    $env:APPDATA = $scratch
    $env:LOCALAPPDATA = $scratch
    $env:NITID_JUMP_LIST_RECORD = Join-Path $scratch "jump-list"
    $env:NITID_NO_SINGLE_INSTANCE = "1"
    $env:NITID_STARTUP_REPORT = "1"
    $env:NITID_EXIT_AFTER_FIRST_FRAME = "interface"
    foreach ($program in "nitid.exe", "nitidw.exe") {
        $said = Join-Path $scratch "$program.txt"
        $run = Start-Process (Join-Path $programs $program) "`"$picture`"" -PassThru -RedirectStandardError $said
        # Read once now, or the code is lost when the process ends.
        $null = $run.Handle
        if (-not $run.WaitForExit(120000)) {
            $run.Kill()
            throw "$program was still running after two minutes, having said:`n$(Get-Content -Raw $said)"
        }
        $lines = Get-Content -Raw $said
        if ($run.ExitCode -ne 0) { throw ("{0} stopped with 0x{1:x8}, having said:`n{2}" -f $program, $run.ExitCode, $lines) }
        foreach ($wanted in "first pixels in", "interface on screen at") {
            if ($lines -notlike "*$wanted*") { throw "$program never said '$wanted':`n$lines" }
        }
        Write-Host "$program`n$lines"
    }
} finally {
    $env:APPDATA, $env:LOCALAPPDATA = $kept
    Remove-Item -Recurse -Force $scratch -ErrorAction SilentlyContinue
}
