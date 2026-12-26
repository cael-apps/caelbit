[CmdletBinding()]
param(
    [string]$OutPath = ""
)

$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Drawing

if ([string]::IsNullOrWhiteSpace($OutPath)) {
    $OutPath = Join-Path $PSScriptRoot "..\assets\icon-source.png"
}

$outDir = Split-Path -Parent $OutPath
if (-not [string]::IsNullOrWhiteSpace($outDir) -and -not (Test-Path -LiteralPath $outDir)) {
    New-Item -ItemType Directory -Force -Path $outDir | Out-Null
}

function New-RoundedRectPath {
    param(
        [float]$X,
        [float]$Y,
        [float]$Width,
        [float]$Height,
        [float]$Radius
    )
    $path = New-Object System.Drawing.Drawing2D.GraphicsPath
    $d = $Radius * 2.0
    $path.AddArc($X, $Y, $d, $d, 180, 90)
    $path.AddArc($X + $Width - $d, $Y, $d, $d, 270, 90)
    $path.AddArc($X + $Width - $d, $Y + $Height - $d, $d, $d, 0, 90)
    $path.AddArc($X, $Y + $Height - $d, $d, $d, 90, 90)
    $path.CloseFigure()
    return $path
}

$size = 1024
$bmp = New-Object System.Drawing.Bitmap($size, $size, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
$g = [System.Drawing.Graphics]::FromImage($bmp)

try {
    $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
    $g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
    $g.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
    $g.CompositingQuality = [System.Drawing.Drawing2D.CompositingQuality]::HighQuality
    $g.Clear([System.Drawing.Color]::Transparent)

    # Rounded squircle (~22% corner radius) matching sibling CaelApps icons
    $pad = 24.0
    $sqSize = [float]($size - 2.0 * $pad) # 976
    $sqRadius = 215.0

    $outerPath = New-RoundedRectPath -X $pad -Y $pad -Width $sqSize -Height $sqSize -Radius $sqRadius
    $bgBrush = New-Object System.Drawing.Drawing2D.LinearGradientBrush(
        [System.Drawing.PointF]::new($pad, $pad),
        [System.Drawing.PointF]::new($pad + $sqSize, $pad + $sqSize),
        [System.Drawing.Color]::FromArgb(255, 0x14, 0x17, 0x1C),
        [System.Drawing.Color]::FromArgb(255, 0x1C, 0x21, 0x28)
    )
    try {
        $g.FillPath($bgBrush, $outerPath)
    } finally {
        $bgBrush.Dispose()
    }

    # Neutral metallic inner rim (#4B5563 -> #2B313A)
    $rimInset = 10.0
    $rimPath = New-RoundedRectPath `
        -X ($pad + $rimInset) `
        -Y ($pad + $rimInset) `
        -Width ($sqSize - 2.0 * $rimInset) `
        -Height ($sqSize - 2.0 * $rimInset) `
        -Radius ($sqRadius - $rimInset)
    $rimBrush = New-Object System.Drawing.Drawing2D.LinearGradientBrush(
        [System.Drawing.PointF]::new($pad, $pad),
        [System.Drawing.PointF]::new($pad + $sqSize, $pad + $sqSize),
        [System.Drawing.Color]::FromArgb(255, 0x4B, 0x55, 0x63),
        [System.Drawing.Color]::FromArgb(255, 0x2B, 0x31, 0x3A)
    )
    $rimPen = New-Object System.Drawing.Pen($rimBrush, 14.0)
    try {
        $g.DrawPath($rimPen, $rimPath)
    } finally {
        $rimPen.Dispose()
        $rimBrush.Dispose()
        $rimPath.Dispose()
    }

    # Subtle dark outer crisp hairline
    $edgePen = New-Object System.Drawing.Pen([System.Drawing.Color]::FromArgb(180, 0x0B, 0x0D, 0x10), 4.0)
    try {
        $g.DrawPath($edgePen, $outerPath)
    } finally {
        $edgePen.Dispose()
        $outerPath.Dispose()
    }

    # Flat Coral Red (#F05252) geometric "01" mark centered in x=188..836, y=264..760
    $coralBrush = New-Object System.Drawing.SolidBrush([System.Drawing.Color]::FromArgb(255, 0xF0, 0x52, 0x52))
    try {
        # "0": rounded stadium with even-odd inner cutout (84px uniform wall thickness)
        $zeroPath = New-Object System.Drawing.Drawing2D.GraphicsPath([System.Drawing.Drawing2D.FillMode]::Alternate)
        $zeroOuter = New-RoundedRectPath -X 188.0 -Y 264.0 -Width 308.0 -Height 496.0 -Radius 132.0
        $zeroInner = New-RoundedRectPath -X 272.0 -Y 348.0 -Width 140.0 -Height 328.0 -Radius 60.0
        $zeroPath.AddPath($zeroOuter, $false)
        $zeroPath.AddPath($zeroInner, $false)
        $g.FillPath($coralBrush, $zeroPath)
        $zeroInner.Dispose()
        $zeroOuter.Dispose()
        $zeroPath.Dispose()

        # "1": bold 84px stem + angled top flag + grounded base bar aligned to baseline y=760
        $stemPath = New-RoundedRectPath -X 668.0 -Y 264.0 -Width 84.0 -Height 496.0 -Radius 12.0
        $g.FillPath($coralBrush, $stemPath)
        $stemPath.Dispose()

        # Angled top flag matching 84px visual weight from (576, 368) up to (668, 264)
        $flagPath = New-Object System.Drawing.Drawing2D.GraphicsPath
        $flagPath.AddLines(@(
            [System.Drawing.PointF]::new(668.0, 264.0),
            [System.Drawing.PointF]::new(708.0, 264.0),
            [System.Drawing.PointF]::new(708.0, 344.0),
            [System.Drawing.PointF]::new(602.0, 444.0),
            [System.Drawing.PointF]::new(568.0, 378.0),
            [System.Drawing.PointF]::new(568.0, 356.0)
        ))
        $flagPath.CloseFigure()
        $g.FillPath($coralBrush, $flagPath)
        $flagPath.Dispose()

        # Grounded base serif bar (x=580..836, y=678..760, 14px rounded corners)
        $basePath = New-RoundedRectPath -X 580.0 -Y 678.0 -Width 256.0 -Height 82.0 -Radius 14.0
        $g.FillPath($coralBrush, $basePath)
        $basePath.Dispose()
    } finally {
        $coralBrush.Dispose()
    }

    $resolvedOut = [System.IO.Path]::GetFullPath($OutPath)
    $bmp.Save($resolvedOut, [System.Drawing.Imaging.ImageFormat]::Png)
    Write-Output "Generated $resolvedOut (${size}x${size})"
} finally {
    $g.Dispose()
    $bmp.Dispose()
}
