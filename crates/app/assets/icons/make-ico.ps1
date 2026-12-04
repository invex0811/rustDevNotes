# Regenerates app.ico from the same geometry as app-icon.svg.
# Run with Windows PowerShell: powershell -File crates\app\assets\icons\make-ico.ps1
Add-Type -AssemblyName System.Drawing

$out = Join-Path $PSScriptRoot 'app.ico'
$sizes = 16, 20, 24, 32, 40, 48, 64, 256
$accent = [System.Drawing.Color]::FromArgb(255, 0xC6, 0xF0, 0x4D)
$ink = [System.Drawing.Color]::FromArgb(255, 0x10, 0x13, 0x0A)

function New-IconPng([int]$size) {
    $bmp = [System.Drawing.Bitmap]::new($size, $size, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
    $g.Clear([System.Drawing.Color]::Transparent)
    $k = $size / 24.0

    # Rounded square, rx = 6 of 24.
    $r = 6 * $k
    $path = [System.Drawing.Drawing2D.GraphicsPath]::new()
    $path.AddArc(0, 0, 2 * $r, 2 * $r, 180, 90)
    $path.AddArc($size - 2 * $r, 0, 2 * $r, 2 * $r, 270, 90)
    $path.AddArc($size - 2 * $r, $size - 2 * $r, 2 * $r, 2 * $r, 0, 90)
    $path.AddArc(0, $size - 2 * $r, 2 * $r, 2 * $r, 90, 90)
    $path.CloseFigure()
    $brush = [System.Drawing.SolidBrush]::new($accent)
    $g.FillPath($brush, $path)

    # Lucide "code-xml" glyph: translate(4.2) scale(0.65), stroke 2.6.
    $pen = [System.Drawing.Pen]::new($ink, [single](2.6 * 0.65 * $k))
    $pen.StartCap = [System.Drawing.Drawing2D.LineCap]::Round
    $pen.EndCap = [System.Drawing.Drawing2D.LineCap]::Round
    $pen.LineJoin = [System.Drawing.Drawing2D.LineJoin]::Round
    $map = { param($x, $y) [System.Drawing.PointF]::new([single]((4.2 + 0.65 * $x) * $k), [single]((4.2 + 0.65 * $y) * $k)) }
    $g.DrawLines($pen, [System.Drawing.PointF[]]@((& $map 18 16), (& $map 22 12), (& $map 18 8)))
    $g.DrawLines($pen, [System.Drawing.PointF[]]@((& $map 6 8), (& $map 2 12), (& $map 6 16)))
    $g.DrawLine($pen, (& $map 14.5 4), (& $map 9.5 20))

    $ms = [System.IO.MemoryStream]::new()
    $bmp.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png)
    $g.Dispose(); $bmp.Dispose(); $pen.Dispose(); $brush.Dispose(); $path.Dispose()
    return , $ms.ToArray()
}

$images = foreach ($s in $sizes) { , (New-IconPng $s) }

$fs = [System.IO.File]::Create($out)
$w = [System.IO.BinaryWriter]::new($fs)
$w.Write([uint16]0); $w.Write([uint16]1); $w.Write([uint16]$sizes.Count)
$offset = 6 + 16 * $sizes.Count
for ($i = 0; $i -lt $sizes.Count; $i++) {
    $s = $sizes[$i]; $len = $images[$i].Length
    $dim = if ($s -ge 256) { 0 } else { $s }
    $w.Write([byte]$dim); $w.Write([byte]$dim); $w.Write([byte]0); $w.Write([byte]0)
    $w.Write([uint16]1); $w.Write([uint16]32); $w.Write([uint32]$len); $w.Write([uint32]$offset)
    $offset += $len
}
foreach ($img in $images) { $w.Write($img) }
$w.Close()
Write-Output "Wrote $out"
