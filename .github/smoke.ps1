# Temporary end-to-end check of the real program (removed before merging to main).
# Runs a build labelled with an older version, so the published release is offered.
param([string]$Built, [string]$Out)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, System.Windows.Forms, System.Drawing
Add-Type @'
using System; using System.Runtime.InteropServices;
public static class Win {
  [DllImport("user32.dll")] public static extern int GetWindowLongW(IntPtr h, int i);
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
}
'@
[void][Win]::SetProcessDPIAware()
New-Item -ItemType Directory -Force $Out, "$env:RUNNER_TEMP\app" | Out-Null
$exe = "$env:RUNNER_TEMP\app\claude-usage-monitor-trelowney.exe"
Copy-Item $Built $exe -Force
$name = 'claude-usage-monitor-trelowney'
$data = "$env:APPDATA\ClaudeCodeUsageMonitor"
$settingsPath = "$data\settings.json"
$headers = @{ Authorization = "Bearer $env:GH_TOKEN"; 'User-Agent' = 'smoke-test' }
$latest = Invoke-RestMethod "https://api.github.com/repos/$env:GITHUB_REPOSITORY/releases/latest" -Headers $headers
$version = $latest.tag_name.TrimStart('v')
$digest = ($latest.assets | Where-Object name -eq "$name.exe").digest -replace '^sha256:', ''
Write-Output "Published release: $version $digest"

function Check([bool]$Ok, [string]$What) {
  if (-not $Ok) { Save-Shot "failed"; throw "SMOKE CHECK DID NOT PASS: $What" }
  Write-Output "PASS  $What"
}
function Save-Shot([string]$File) {
  $b = [System.Windows.Forms.SystemInformation]::VirtualScreen
  $bmp = New-Object System.Drawing.Bitmap $b.Width, $b.Height
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  $g.CopyFromScreen($b.Location, [System.Drawing.Point]::Empty, $b.Size)
  $bmp.Save("$Out\$File.png"); $g.Dispose(); $bmp.Dispose()
}
function Get-AppWindows {
  $ids = @(Get-Process $name -ErrorAction SilentlyContinue | ForEach-Object Id)
  $root = [System.Windows.Automation.AutomationElement]::RootElement
  foreach ($w in $root.FindAll('Children', [System.Windows.Automation.Condition]::TrueCondition)) {
    if ($ids -contains $w.Current.ProcessId) { $w }
  }
}
function Get-Buttons($Window) {
  $c = New-Object System.Windows.Automation.PropertyCondition ([System.Windows.Automation.AutomationElement]::ControlTypeProperty), ([System.Windows.Automation.ControlType]::Button)
  @($Window.FindAll('Descendants', $c))
}
function Wait-Prompt([int]$Seconds) {
  $until = (Get-Date).AddSeconds($Seconds)
  while ((Get-Date) -lt $until) {
    foreach ($w in @(Get-AppWindows)) {
      if ($w.Current.ClassName -eq '#32770') { Start-Sleep 1; return $w }
    }
    Start-Sleep -Milliseconds 500
  }
}
function Press($Window, [string]$Label) {
  $button = Get-Buttons $Window | Where-Object { $_.Current.Name -eq $Label } | Select-Object -First 1
  Check ($null -ne $button) "the dialog has the button '$Label'"
  $button.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
}
function Stop-App {
  Get-Process $name -ErrorAction SilentlyContinue | Stop-Process -Force
  Start-Sleep 2
}
function Read-Settings { Get-Content $settingsPath -Raw | ConvertFrom-Json }
# Make the next start check for updates again.
function Reset-CheckTime {
  $s = Read-Settings; $s.PSObject.Properties.Remove('last_update_check_unix')
  [IO.File]::WriteAllText($settingsPath, ($s | ConvertTo-Json -Depth 20))
}
function Is-Running { $null -ne (Get-Process $name -ErrorAction SilentlyContinue) }

Write-Output '== 1. First start offers the release; Not now'
Start-Process $exe -ArgumentList '--diagnose'
$p = Wait-Prompt 60
Check ($null -ne $p) 'the update dialog opens at startup'
Save-Shot '1-update-dialog'
$labels = @(Get-Buttons $p | ForEach-Object { $_.Current.Name })
Write-Output "      buttons: $($labels -join ' | ')"
$style = [Win]::GetWindowLongW([IntPtr]$p.Current.NativeWindowHandle, -20)
Check (($style -band 8) -ne 0) 'the dialog callback ran (dialog is topmost)'
Press $p 'Not now'; Start-Sleep 3
Check ($null -eq (Wait-Prompt 2)) 'Not now closes the dialog'
Check (Is-Running) 'the program keeps running'
Check (-not (Read-Settings).skipped_update_version) 'Not now does not skip the version'
Stop-App

Write-Output '== 2. Next start asks again; Skip this version'
Reset-CheckTime
Start-Process $exe
$p = Wait-Prompt 60
Check ($null -ne $p) 'the dialog opens again on the next start'
Press $p 'Skip this version'; Start-Sleep 3
Check ((Read-Settings).skipped_update_version -eq $version) "Skip remembers $version"
Stop-App

Write-Output '== 3. Skip survives a restart; widget and dashboard run'
Reset-CheckTime
Start-Process $exe
Check ($null -eq (Wait-Prompt 20)) 'the skipped version is not offered again'
Check (Is-Running) 'the widget keeps running'
Check ($null -ne (Read-Settings).last_update_check_unix) 'the update check itself did run'
Save-Shot '2-widget'
Start-Process $exe -ArgumentList '--dashboard'
$dash = $null; $until = (Get-Date).AddSeconds(30)
while (-not $dash -and (Get-Date) -lt $until) {
  Start-Sleep 1
  $dash = @(Get-AppWindows) | Where-Object { $_.Current.Name -like '*Usage Monitor*trelowney*' -and $_.Current.BoundingRectangle.Width -gt 400 } | Select-Object -First 1
}
Check ($null -ne $dash) 'the dashboard window opens'
Start-Sleep 6
Save-Shot '3-dashboard'
Check (@(Get-AppWindows | Where-Object { $_.Current.Name -like '*Usage Monitor*trelowney*' }).Count -gt 0) 'the dashboard stays open'
Stop-App

Write-Output '== 4. Download and install replaces the program and restarts it'
$s = Read-Settings; $s.PSObject.Properties.Remove('skipped_update_version'); $s.PSObject.Properties.Remove('last_update_check_unix')
[IO.File]::WriteAllText($settingsPath, ($s | ConvertTo-Json -Depth 20))
Start-Process $exe
$p = Wait-Prompt 60
Check ($null -ne $p) 'the dialog opens'
Press $p 'Download and install'
$until = (Get-Date).AddSeconds(90); $hash = ''
while ($hash -ne $digest -and (Get-Date) -lt $until) {
  Start-Sleep 2
  try { $hash = (Get-FileHash $exe -Algorithm SHA256).Hash.ToLower() } catch { $hash = '' }
}
Check ($hash -eq $digest) "the program on disk is now the published $version"
Start-Sleep 8
Check (Is-Running) 'the updated program was started again'
Save-Shot '4-after-update'
Stop-App
Write-Output 'All smoke checks passed.'
