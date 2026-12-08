
Add-Type -AssemblyName System.Windows.Forms
foreach ($s in [System.Windows.Forms.Screen]::AllScreens) {
    Write-Output ("{0} primary={1} bounds=({2},{3})-({4},{5})" -f $s.DeviceName, $s.Primary, $s.Bounds.X, $s.Bounds.Y, $s.Bounds.Right, $s.Bounds.Bottom)
}
