param(
    [Parameter(Mandatory = $true)][string]$ExePath,
    [Parameter(Mandatory = $true)][string]$DataDir,
    [string]$TaskName = "DeskNestFileOp"
)

$ErrorActionPreference = "Stop"
$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$principalCheck = New-Object Security.Principal.WindowsPrincipal($identity)
if (-not $principalCheck.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw "Administrator privileges are required to install the file helper."
}

$exe = (Resolve-Path -LiteralPath $ExePath).Path
$data = [IO.Path]::GetFullPath($DataDir)
$userHome = $env:USERPROFILE
$publicRoot = if ($env:PUBLIC) { $env:PUBLIC } else { "C:\Users\Public" }
$publicDesktop = Join-Path $publicRoot "Desktop"
$sid = $identity.User.Value
$arguments = "--fileop-service `"$data`" `"$userHome`" `"$publicDesktop`" `"$sid`""
$action = New-ScheduledTaskAction -Execute $exe -Argument $arguments
$principal = New-ScheduledTaskPrincipal -UserId "SYSTEM" -LogonType ServiceAccount -RunLevel Highest
$trigger = New-ScheduledTaskTrigger -AtStartup
$settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -RestartCount 999 -RestartInterval (New-TimeSpan -Minutes 1) -ExecutionTimeLimit ([TimeSpan]::Zero)
Register-ScheduledTask -TaskName $TaskName -Action $action -Principal $principal -Trigger $trigger -Settings $settings -Force | Out-Null
Start-ScheduledTask -TaskName $TaskName
Write-Host "Persistent file helper task installed and started: $TaskName"
