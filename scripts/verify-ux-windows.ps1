# Run from the workspace root on an interactive Windows desktop after building mc-ui.
# Uses Windows UI Automation on a disposable portable copy, without sending global keys.
param(
    [string]$Gui = 'target/debug/media-conv-gui.exe',
    [ValidateSet('Search', 'Batch', 'Control', 'Tracks', 'Edit', 'Images', 'Metadata', 'Presets', 'Merge', 'Tools', 'Settings', 'Accessibility')]
    [string[]]$Cases = @('Search', 'Batch', 'Control', 'Tracks', 'Edit', 'Images', 'Metadata', 'Presets', 'Merge', 'Tools', 'Settings', 'Accessibility')
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes
if ($Cases -contains 'Merge' -and !('TestFilePicker' -as [type])) {
    # The native multi-select file name edit may not support UIA ValuePattern.
    Add-Type @'
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class TestFilePicker {
    delegate bool Visit(IntPtr hwnd, IntPtr param);
    [DllImport("user32.dll")] static extern bool EnumChildWindows(IntPtr parent, Visit cb, IntPtr param);
    [DllImport("user32.dll")] static extern int GetDlgCtrlID(IntPtr hwnd);
    [DllImport("user32.dll")] static extern int GetClassName(IntPtr hwnd, StringBuilder buffer, int length);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern IntPtr SendMessage(IntPtr hwnd, int msg, IntPtr w, string text);
    [DllImport("user32.dll")] static extern bool PostMessage(IntPtr hwnd, int msg, IntPtr w, IntPtr l);
    public static bool Select(int pid, IntPtr dialog, string path) {
        uint owner;
        GetWindowThreadProcessId(dialog, out owner);
        if (owner != pid) return false;
        var name = new StringBuilder(64);
        GetClassName(dialog, name, name.Capacity);
        if (name.ToString() != "#32770") return false;
        if (String.IsNullOrEmpty(path)) return PostMessage(dialog, 0x10, IntPtr.Zero, IntPtr.Zero); // WM_CLOSE
        var field = IntPtr.Zero;
        EnumChildWindows(dialog, delegate(IntPtr hwnd, IntPtr _) {
            int id = GetDlgCtrlID(hwnd);
            GetClassName(hwnd, name, name.Capacity);
            if ((id == 1001 || id == 1148) && name.ToString() == "Edit") field = hwnd;
            return true;
        }, IntPtr.Zero);
        GetWindowThreadProcessId(field, out owner);
        return field != IntPtr.Zero && owner == pid && SendMessage(field, 0x0C, IntPtr.Zero, path) != IntPtr.Zero // WM_SETTEXT
            && PostMessage(dialog, 0x111, new IntPtr(1), IntPtr.Zero); // WM_COMMAND, IDOK
    }
}
'@
}
$guiPath = (Resolve-Path -LiteralPath $Gui).Path
$temp = [IO.Path]::GetTempPath()
if (Test-Path -LiteralPath (Join-Path $temp 'opencode') -PathType Container) { $temp = Join-Path $temp 'opencode' }
$work = Join-Path $temp ('mc ux ' + [char]0x8f6c + [char]0x6362 + ' ' + [guid]::NewGuid())
$exe = Join-Path $work 'media-conv-gui.exe'
$configPath = Join-Path $work 'data\config.json'
$app = $null

function New-Sample([string]$name, [string[]]$options) {
    $path = Join-Path $work $name
    & ffmpeg -nostdin -v error @options $path
    if ($LASTEXITCODE) { throw "Could not create $name" }
    $path
}
function Read-Media([string]$path) {
    $json = & ffprobe -v error -show_streams -show_format -of json $path
    if ($LASTEXITCODE) { throw "Unreadable: $path" }
    ($json -join "`n") | ConvertFrom-Json
}
function Stop-TestWindow {
    if ($app -and !$app.HasExited) {
        $app.Refresh()
        $null = $app.CloseMainWindow()
        if (!$app.WaitForExit(6000)) {
            $app.Kill()
            $app.WaitForExit()
            throw 'The test window did not exit normally'
        }
    }
}
function Open-TestWindow([string[]]$files, $policy = 'auto_rename', $limit = 2, [switch]$ReuseConfig) {
    Stop-TestWindow
    $config = @{
        theme = 'light'; language = 'en-US'; max_concurrency = $limit
        default_output_dir = $work; hw_accel = 'software'; collision_policy = $policy
        post_action = 'none'; tools = @{gifski = (Join-Path $work 'custom tools\gifski.exe')}
    }
    if (!$ReuseConfig) { [IO.File]::WriteAllText($configPath, ($config | ConvertTo-Json)) }
    $arguments = $files | ForEach-Object { '"' + $_ + '"' }
    $script:app = Start-Process $exe -WorkingDirectory $work -PassThru -ArgumentList $arguments
    $until = [DateTime]::UtcNow.AddSeconds(10)
    do {
        Start-Sleep -Milliseconds 150
        $app.Refresh()
        if ($app.HasExited) { throw 'The GUI exited early' }
    } while ((!$app.MainWindowHandle.ToInt64() -or $app.MainWindowTitle -ne 'Media Converter') -and [DateTime]::UtcNow -lt $until)
    Start-Sleep -Milliseconds 800
    $app.Refresh()
    $script:window = [Windows.Automation.AutomationElement]::FromHandle($app.MainWindowHandle)
    $null = Find-Control '^Settings$' 'Button'
}
function Get-Controls {
    # Collect properties in one UIA call. Per-node round trips can let the
    # running job finish before we have a chance to exercise cancellation.
    $cache = New-Object Windows.Automation.CacheRequest
    foreach ($property in 'NameProperty','ControlTypeProperty','IsEnabledProperty') {
        $cache.Add([Windows.Automation.AutomationElement]::$property)
    }
    $scope = $cache.Activate()
    try { $window.FindAll([Windows.Automation.TreeScope]::Descendants, [Windows.Automation.Condition]::TrueCondition) }
    finally { $scope.Dispose() }
}
function Find-Control([string]$pattern, [string]$role = '.', [bool]$enabled = $true) {
    $until = [DateTime]::UtcNow.AddSeconds(12)
    do {
        $found = Get-Controls | Where-Object {
            $_.Cached.Name -match $pattern -and $_.Cached.ControlType.ProgrammaticName -match $role -and
                (!$enabled -or $_.Cached.IsEnabled)
        } | Select-Object -First 1
        if ($found) { return $found }
        Start-Sleep -Milliseconds 120
    } while ([DateTime]::UtcNow -lt $until)
    $names = Get-Controls | ForEach-Object { $_.Cached.Name -replace [regex]::Escape($work),'<work>' } | Where-Object { $_ } | Select-Object -Last 26
    throw "Missing $role $pattern. Available: $($names -join ', ')"
}
function Click-Control([string]$pattern) {
    $node = Find-Control $pattern 'Button|CheckBox'
    foreach ($kind in @([Windows.Automation.InvokePattern]::Pattern, [Windows.Automation.TogglePattern]::Pattern, [Windows.Automation.SelectionItemPattern]::Pattern)) {
        $action = $null
        if ($node.TryGetCurrentPattern($kind, [ref]$action)) {
            if ($action -is [Windows.Automation.TogglePattern]) { $action.Toggle() }
            elseif ($action -is [Windows.Automation.SelectionItemPattern]) { $action.Select() }
            else { $action.Invoke() }
            Start-Sleep -Milliseconds 180
            return
        }
    }
    throw "No action on $pattern"
}
function Get-Field([string]$label) {
    # A page change or a completed probe can replace the control between
    # enumerating the tree and asking for its pattern. Reacquire by name.
    $until = [DateTime]::UtcNow.AddSeconds(4)
    do {
        $edit = Find-Control ('^' + [regex]::Escape($label) + '$') 'Edit' $false
        $value = $null
        try {
            if ($edit.TryGetCurrentPattern([Windows.Automation.ValuePattern]::Pattern, [ref]$value)) { return $value }
        } catch [Windows.Automation.ElementNotAvailableException] { }
        Start-Sleep -Milliseconds 100
    } while ([DateTime]::UtcNow -lt $until)
    throw "No ValuePattern on $label"
}
function Set-Field([string]$label, [string]$value) {
    (Get-Field $label).SetValue($value)
    Start-Sleep -Milliseconds 240
    if ((Get-Field $label).Current.Value -cne $value) { throw "$label did not accept $value" }
}
function Assert-AccessibleValue([string]$pattern, [string]$role, [string]$expected) {
    $control = Find-Control $pattern $role
    $actual = $control.GetCurrentPropertyValue([Windows.Automation.ValuePattern]::ValueProperty)
    if ($actual -cne $expected) { throw "Unexpected $role value for $pattern : $actual" }
}

# Only interact with the file picker owned by this test process. Native
# Windows dialogs live in a separate top-level window from the egui tree.
function Add-MergeClip([string]$path) {
    Click-Control '^Add Files to Merge$'
    $owned = New-Object Windows.Automation.PropertyCondition([Windows.Automation.AutomationElement]::ProcessIdProperty, $app.Id)
    $until = [DateTime]::UtcNow.AddSeconds(10)
    do {
        Start-Sleep -Milliseconds 200
        $dialog = [Windows.Automation.AutomationElement]::RootElement.FindAll([Windows.Automation.TreeScope]::Children, $owned) |
            Where-Object { $_.Current.ClassName -eq '#32770' } | Select-Object -First 1
        if (!$dialog) { continue }
        $handle = [IntPtr]$dialog.Current.NativeWindowHandle
        if ([TestFilePicker]::Select($app.Id, $handle, $path)) {
            try {
                $null = Find-Control ('^Remove ' + [regex]::Escape($path) + '$') 'Button'
            } catch {
                $null = [TestFilePicker]::Select($app.Id, $handle, $null)
                throw
            }
            return
        }
    } while ([DateTime]::UtcNow -lt $until)
    throw 'Could not access the native file picker'
}

try {
    $null = New-Item -ItemType Directory -Path $work
    Copy-Item -LiteralPath $guiPath -Destination $exe
    $null = New-Item -ItemType File -Path (Join-Path $work '.portable')
    foreach ($sub in @('data', 'a', 'b')) { $null = New-Item -ItemType Directory -Path (Join-Path $work $sub) }
    $red = New-Sample 'a\same.mkv' @('-f','lavfi','-i','color=red:s=320x180:r=24:d=5','-c:v','libx264','-metadata','title=Red')
    $blue = New-Sample 'b\same.mkv' @('-f','lavfi','-i','color=blue:s=320x180:r=24:d=5','-c:v','libx264','-metadata','title=Blue')
    if ($Cases -contains 'Search') {
        $clips = foreach ($i in 1..24) {
            $clip = Join-Path $work ('clip {0:D2}.mkv' -f $i)
            Copy-Item $red $clip
            $clip
        }
        Open-TestWindow $clips
        Set-Field 'Find task Ctrl+F' 'clip 23'
        Click-Control '^Settings$'
        Click-Control '^Convert$'
        $null = Find-Control '^Preset 23\. .*clip 23\.mkv$' 'ComboBox'
        if ((Get-Field 'Find task Ctrl+F').Current.Value -ne 'clip 23') { throw 'Lost search after navigation' }
        Click-Control '^Clear filters$'
        $row = Find-Control '^Preset 23\. .*clip 23\.mkv$' 'ComboBox'
        if (!$window.Current.BoundingRectangle.Contains($row.Current.BoundingRectangle)) { throw 'Row 23 is outside the window' }
        Write-Output 'Search: returned to row 23 after clearing the filter'
    }
    if ($Cases -contains 'Batch') {
        foreach ($policy in @('auto_rename', 'skip', 'overwrite')) {
            $dest = Join-Path $work $policy
            Open-TestWindow @($red,$blue) $policy
            Set-Field 'Output Dir' $dest
            Click-Control '^Update ready tasks$'
            Click-Control '^Start ready \(2\)$'
            $expected = if ($policy -eq 'skip') { '1 finished.+1 skipped' } else { '2 finished.+0 skipped' }
            $null = Find-Control $expected
            $files = @(Get-ChildItem -LiteralPath $dest -File | Sort-Object Name)
            $expectedCount = if ($policy -eq 'auto_rename') { 2 } else { 1 }
            if ($files.Count -ne $expectedCount) { throw "Unexpected file count for $policy" }
            $titles = @($files | ForEach-Object { (Read-Media $_.FullName).format.tags.title } | Sort-Object)
            $expectedTitles = @{auto_rename='Blue,Red';skip='Red';overwrite='Blue'}
            if (($titles -join ',') -ne $expectedTitles[$policy]) { throw "Incorrect $policy results: $titles" }
            Write-Output "Batch: $policy => $titles"
        }
    }
    if ($Cases -contains 'Control') {
        $segment = New-Sample 'segment.mkv' @('-f','lavfi','-i','testsrc2=s=1280x720:r=30:d=5','-c:v','libx264','-preset','veryfast','-crf','32')
        $long = New-Sample 'long.mkv' @('-stream_loop','59','-i',$segment,'-c','copy')
        Open-TestWindow @($long,$blue) 'auto_rename' 1
        Click-Control '^Start ready \(2\)$'
        Click-Control '^Pause dispatch$'
        $null = Find-Control '^Paused$'
        Click-Control '^Settings$'
        Click-Control '^View queue$'
        Click-Control '^Clear All$'
        $null = Find-Control '^Running: 1\. Waiting: 1\.'
        Click-Control '^Cancel and clear$'
        $null = Find-Control '^Undo removal$'
        $left = @(Get-ChildItem -LiteralPath $work -File -Force | Where-Object { $_.Name -match '\.part\.|_converted\.mp4' })
        if ($left) { throw "Unexpected output after cancellation: $($left.Name -join ', ')" }
        Click-Control '^Undo removal$'
        $null = Find-Control '^Requeue .*long\.mkv$'
        Write-Output 'Control: paused the waiting task, navigated back, cancelled and cleared, restored rows'
    }
    if ($Cases -contains 'Tracks') {
        $multi = New-Sample 'audio order.mkv' @('-i',$red,'-f','lavfi','-i','anullsrc=cl=stereo:d=1','-map','0:v','-map','1:a','-map','1:a','-c:v','copy','-c:a','aac','-metadata:s:a:0','language=eng','-metadata:s:a:1','language=jpn')
        Open-TestWindow @($multi)
        Click-Control '^Select tracks '
        Click-Control '^#2 .*jpn'
        Click-Control '^#1 .*eng'
        Click-Control '^Hide tracks '
        Click-Control '^Select tracks '
        Click-Control '^Edit 1\.'
        Click-Control '^Apply to original task$'
        Click-Control '^Start ready \(1\)$'
        $null = Find-Control '1 finished.+0 failed'
        $streams = (Read-Media (Join-Path $work 'audio order_converted.mp4')).streams
        $order = ($streams | Where-Object codec_type -eq 'audio' | ForEach-Object { $_.tags.language }) -join ','
        if ($order -ne 'jpn,eng') { throw "Wrong audio order: $order" }
        Write-Output "Tracks: $order after collapse, reopen and edit"
    }
    if ($Cases -contains 'Edit') {
        Open-TestWindow @($red) 'skip'
        Click-Control '^Edit 1\.'
        Set-Field 'Source start (s)' 'abc'
        Click-Control '^Export a copy$'
        $null = Find-Control 'Enter a non-negative time'
        Set-Field 'Source start (s)' '1'
        Set-Field 'Source end (s, blank = end)' '4'
        $copy = (Get-Field 'Copy destination').Current.Value
        Click-Control '^Export a copy$'
        $null = Find-Control 'Last submission.*Finished'
        $time = [double](Read-Media $copy).format.duration
        if ([math]::Abs($time - 3) -gt 0.1) { throw "Incorrect clip duration: $time" }
        Click-Control '^Compress$'
        Set-Field 'Input File' $blue
        Set-Field 'Output File' $copy
        $old = [Convert]::ToBase64String([IO.File]::ReadAllBytes($copy))
        Click-Control '^Run$'
        $null = Find-Control 'Last submission.*Skipped'
        if ([Convert]::ToBase64String([IO.File]::ReadAllBytes($copy)) -cne $old) { throw 'Compression replaced protected output' }
        Write-Output "Edit: corrected invalid start, ${time}s copy; compression skipped existing file"
    }
    if ($Cases -contains 'Images') {
        $first = New-Sample 'first.png' @('-i',$red,'-frames:v','1')
        $last = New-Sample 'last.png' @('-i',$blue,'-frames:v','1')
        $bad = Join-Path $work 'broken.png'
        [IO.File]::WriteAllText($bad,'invalid')
        Open-TestWindow @($first,$bad,$last)
        $dir = Join-Path $work 'images'
        Set-Field 'Output Directory' $dir
        Click-Control '^Convert all images$'
        $null = Find-Control '^Retry failed only$' 'Button'
        $good = @(Get-ChildItem -LiteralPath $dir -File)
        if ($good.Count -ne 2 -or (Test-Path (Join-Path $dir 'broken.webp'))) { throw 'Unexpected image outputs' }
        Copy-Item $last $bad -Force
        Click-Control '^Retry failed only$'
        $null = Find-Control '^Reveal .*broken\.webp$' 'Button'
        foreach ($f in $good) {
            if ((Get-Item $f.FullName).LastWriteTimeUtc -ne $f.LastWriteTimeUtc) { throw 'Rewrote a good image' }
        }
        $null = Read-Media (Join-Path $dir 'broken.webp')
        Write-Output 'Images: converted two, repaired the third, retried only that file'
    }
    if ($Cases -contains 'Metadata') {
        Open-TestWindow @($red)
        Click-Control '^Metadata$'
        Set-Field 'Input File' $blue
        Click-Control '^Read Tags$'
        $null = Find-Control '^Editing:'
        if ((Get-Field 'Title').Current.Value -ne 'Blue') { throw 'No Blue tags' }
        Set-Field 'Artist' 'Auditor'
        Set-Field 'Input File' $red
        if ((Get-Field 'Title').Current.Value -or (Get-Field 'Artist').Current.Value) { throw 'Stale tags' }
        $null = Find-Control '^Saved draft:'
        Click-Control '^Read Tags$'
        $null = Find-Control '^Editing:'
        $copy = Join-Path $work 'tags.mp4'
        Set-Field 'Output File' $copy
        Click-Control '^Write & Save$'
        $null = Find-Control '^Finished:'
        $tags = (Read-Media $copy).format.tags
        if ($tags.title -ne 'Red' -or $tags.artist) { throw 'Cross-file metadata leak' }
        Write-Output 'Metadata: Blue draft retained separately, Red saved without the previous artist'
    }
    if ($Cases -contains 'Presets') {
        Open-TestWindow @($red)
        Click-Control '^Presets$'
        Click-Control '^Custom$'
        $null = Find-Control '^No custom presets\.'
        Click-Control '^Web$'
        Click-Control '^Apply TikTok Vertical 1080x1920$'
        $null = Find-Control '^Affected tasks: 1'
        Click-Control '^Apply$'
        $null = Find-Control '1080.1920 30 fps'
        Click-Control '^Start ready \(1\)$'
        $null = Find-Control '1 finished.+0 failed'
        $stream = (Read-Media (Join-Path $work 'same_converted.mp4')).streams[0]
        if ($stream.width -ne 1080 -or $stream.height -ne 1920 -or $stream.display_aspect_ratio -ne '9:16' -or $stream.avg_frame_rate -ne '30/1') {
            throw 'Vertical preset does not match its preview'
        }
        Write-Output 'Presets: selected Web preset, confirmed one row, received 1080x1920 9:16 30 fps'
    }
    if ($Cases -contains 'Merge') {
        $badClip = New-Sample 'incompatible.mkv' @('-i',$red,'-c:v','ffv1')
        $merged = Join-Path $work 'joined.mp4'
        [IO.File]::WriteAllText($merged, 'old')
        Open-TestWindow @($red) 'overwrite'
        Click-Control '^Merge$'
        Add-MergeClip $blue
        Add-MergeClip $badClip
        Set-Field 'Merged Output File' $merged
        Click-Control '^Run$'
        $null = Find-Control '^Clip 2: .*Convert to match or remove this clip\.'
        Click-Control '^Technical details$'
        $null = Find-Control '^Copy details$' 'Button'
        if ([IO.File]::ReadAllText($merged) -cne 'old') { throw 'Invalid merge replaced an existing file' }
        Click-Control '^Remove .*incompatible\.mkv$'
        Add-MergeClip $red
        Click-Control '^Move Up .*\\a\\same\.mkv$'
        $null = Find-Control '^1\. .*\\a\\same\.mkv$'
        Click-Control '^Run$'
        $null = Find-Control 'Last submission.*Finished'
        $time = [double](Read-Media $merged).format.duration
        if ([math]::Abs($time - 10) -gt 0.12) { throw "Incorrect merged duration: $time" }
        Write-Output "Merge: rejected incompatible clip 2, kept old output, reordered and merged to ${time}s"
    }
    if ($Cases -contains 'Tools') {
        Open-TestWindow @($red)
        Click-Control '^GIF & Tools$'
        Set-Field 'Input File' $red
        $gif = Join-Path $work 'test.gif'
        Set-Field 'Output File' $gif
        Click-Control '^Run$'
        $null = Find-Control '^Finished: .*test\.gif$'
        if ((Read-Media $gif).streams[0].codec_name -ne 'gif') { throw 'Unreadable GIF' }
        Click-Control '^Extract Frames$'
        $frames = Join-Path $work 'frames'
        Set-Field 'Output Dir' $frames
        Click-Control '^Run$'
        $null = Find-Control '^Finished: .*frames$'
        $pictures = @(Get-ChildItem -LiteralPath $frames -File)
        if (!$pictures.Count) { throw 'No frames delivered' }
        $null = Read-Media $pictures[0].FullName
        Click-Control '^Video to GIF$'
        if ((Get-Field 'Output File').Current.Value -cne $gif) { throw 'Lost GIF destination' }
        Write-Output "Tools: GIF and $($pictures.Count) frames delivered, separate destinations retained"
    }
    if ($Cases -contains 'Settings') {
        Open-TestWindow @($red)
        $before = [IO.File]::ReadAllText($configPath)
        $dest = Join-Path $work 'new default'
        Click-Control '^Settings$'
        Set-Field 'Default Output Dir' $dest
        $lock = [IO.File]::Open($configPath, 'Open', 'Read', 'Read')
        try {
            Click-Control '^Save Settings$'
            $null = Find-Control '^Cannot save\.'
            $null = Find-Control '^Unsaved'
            if ([IO.File]::ReadAllText($configPath) -cne $before) { throw 'Old config changed on save failure' }
        } finally { $lock.Dispose() }
        Click-Control '^Save Settings$'
        $null = Find-Control '^Settings saved:'
        $saved = [IO.File]::ReadAllText($configPath) | ConvertFrom-Json
        if ($saved.tools.gifski -cne ($before | ConvertFrom-Json).tools.gifski) { throw 'Lost custom tool path' }
        Open-TestWindow @($red) -ReuseConfig
        if ((Get-Field 'Output Dir').Current.Value -cne $dest) { throw 'Output directory did not survive restart' }
        Write-Output 'Settings: kept locked config, saved after unlock, preserved custom tool path and restored output directory'
    }
    if ($Cases -contains 'Accessibility') {
        # Restrict only the test process's search path, after generating the samples.
        $savedPath = $env:PATH
        try {
            $env:PATH = "$env:SystemRoot\System32;$env:SystemRoot"
            Open-TestWindow @($red)
        } finally { $env:PATH = $savedPath }
        $preset = 'mp4-h264-1080p'
        $row = ' 1\. ' + [regex]::Escape($red) + '$'
        Assert-AccessibleValue '^Batch Preset$' 'ComboBox' $preset
        Assert-AccessibleValue '^Concurrency$' 'Spinner' '2'
        Assert-AccessibleValue '^Output Dir$' 'Edit' $work
        Assert-AccessibleValue ('^Preset' + $row) 'ComboBox' $preset
        Click-Control '^View tool status$'
        $null = Find-Control 'Missing required tools: ffmpeg, ffprobe'
        $null = Find-Control '^Required .*PATH$'
        Click-Control '^English$'
        $null = Find-Control '\u7f3a\u5c11\u5fc5\u9700\u5de5\u5177\uff1affmpeg, ffprobe'
        $null = Find-Control '^\u5fc5\u9700 .*PATH$'
        Click-Control '^\u683c\u5f0f\u8f6c\u6362$'
        Assert-AccessibleValue '^\u6279\u91cf\u9884\u8bbe$' 'ComboBox' $preset
        Assert-AccessibleValue '^\u5e76\u53d1\u6570$' 'Spinner' '2'
        Assert-AccessibleValue '^\u8f93\u51fa\u76ee\u5f55$' 'Edit' $work
        Assert-AccessibleValue ('^\u8f93\u51fa\u9884\u8bbe' + $row) 'ComboBox' $preset
        Write-Output 'Accessibility: four labeled controls with roles and values, missing-tool recovery in English and Chinese'
    }
} catch {
    Write-Warning "$_ $($_.ScriptStackTrace)"
    throw
} finally {
    try { Stop-TestWindow } finally {
        # Windows can briefly retain a handle to the process working directory.
        for ($i = 0; Test-Path -LiteralPath $work; $i++) {
            try { Remove-Item -LiteralPath $work -Recurse -Force; break }
            catch [IO.IOException] {
                if ($i -ge 10) { throw }
                Start-Sleep -Milliseconds 300
            }
        }
    }
}
