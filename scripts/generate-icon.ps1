[CmdletBinding()]
param(
    [string]$SourcePng = "",
    [string]$OutDir = "",
    [switch]$EmitLinuxPng
)

$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Drawing

if ([string]::IsNullOrWhiteSpace($SourcePng)) {
    $defaultSource = Join-Path $PSScriptRoot "..\assets\icon-source.png"
    if (Test-Path $defaultSource) {
        $SourcePng = $defaultSource
    } else {
        $fallbackSource = Join-Path $PSScriptRoot "..\app\icons\icon.png"
        Write-Warning "Master icon assets\icon-source.png not found; falling back to $fallbackSource"
        $SourcePng = $fallbackSource
    }
}
if ([string]::IsNullOrWhiteSpace($OutDir)) {
    $OutDir = Join-Path $PSScriptRoot "..\app\icons"
}

if (-not (Test-Path $SourcePng)) {
    throw "Missing source icon PNG: $SourcePng"
}

if (-not (Test-Path $OutDir)) {
    New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
}

$resolvedSource = (Resolve-Path $SourcePng).Path
$resolvedOut = (Resolve-Path $OutDir).Path

$srcBytes = [System.IO.File]::ReadAllBytes($resolvedSource)
$srcStream = [System.IO.MemoryStream]::new($srcBytes)
$srcImg = [System.Drawing.Image]::FromStream($srcStream)
try {
    if ($srcImg.Width -ne $srcImg.Height) {
        Write-Warning "Source icon is not square ($($srcImg.Width)x$($srcImg.Height)); output will be stretched to square frames."
    }
    if ($srcImg.Width -lt 512 -or $srcImg.Height -lt 512) {
        Write-Warning "Source icon is smaller than the recommended 512x512 minimum ($($srcImg.Width)x$($srcImg.Height))."
    }

    function New-ResizedFrame {
        param(
            [int]$Size,
            [switch]$AsIcoDib
        )

        $bmp = New-Object System.Drawing.Bitmap($Size, $Size, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
        $g = [System.Drawing.Graphics]::FromImage($bmp)
        $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::HighQuality
        $g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
        $g.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
        $g.CompositingQuality = [System.Drawing.Drawing2D.CompositingQuality]::HighQuality
        $g.Clear([System.Drawing.Color]::Transparent)
        $g.DrawImage($srcImg, 0, 0, $Size, $Size)

        $ms = New-Object System.IO.MemoryStream
        if ($AsIcoDib) {
            $rect = New-Object System.Drawing.Rectangle(0, 0, $Size, $Size)
            $bmpData = $bmp.LockBits($rect, [System.Drawing.Imaging.ImageLockMode]::ReadOnly, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
            $bwFrame = New-Object System.IO.BinaryWriter($ms, [System.Text.Encoding]::UTF8, $true)
            try {
                $stride = [Math]::Abs($bmpData.Stride)
                $raw = New-Object byte[] ($stride * $Size)
                [System.Runtime.InteropServices.Marshal]::Copy($bmpData.Scan0, $raw, 0, $raw.Length)

                $rowBytes = $Size * 4
                $xorSize = $rowBytes * $Size
                $andStride = [int]([Math]::Floor(($Size + 31) / 32) * 4)
                $andMask = New-Object byte[] ($andStride * $Size)

                # BITMAPINFOHEADER (40 bytes) for 32bpp BI_RGB bottom-up DIB
                $bwFrame.Write([uint32]40)           # biSize
                $bwFrame.Write([int32]$Size)         # biWidth
                $bwFrame.Write([int32]($Size * 2))   # biHeight (XOR + AND)
                $bwFrame.Write([uint16]1)            # biPlanes
                $bwFrame.Write([uint16]32)           # biBitCount
                $bwFrame.Write([uint32]0)            # biCompression (BI_RGB)
                $bwFrame.Write([uint32]$xorSize)     # biSizeImage
                $bwFrame.Write([int32]0)             # biXPelsPerMeter
                $bwFrame.Write([int32]0)             # biYPelsPerMeter
                $bwFrame.Write([uint32]0)            # biClrUsed
                $bwFrame.Write([uint32]0)            # biClrImportant

                for ($y = $Size - 1; $y -ge 0; $y--) {
                    $bwFrame.Write($raw, $y * $stride, $rowBytes)
                }
                $bwFrame.Write($andMask, 0, $andMask.Length)
                $bwFrame.Flush()
            } finally {
                $bmp.UnlockBits($bmpData)
                $bwFrame.Dispose()
            }
            $frameBytes = $ms.ToArray()
        } else {
            $bmp.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png)
            $frameBytes = $ms.ToArray()
        }
        $ms.Dispose()

        $g.Dispose()
        $bmp.Dispose()
        return ,$frameBytes
    }

    $icoSizes = @(@(16, 24, 32, 48, 64, 256) | Where-Object { $srcImg.Width -ge $_ -and $srcImg.Height -ge $_ })
    if ($icoSizes.Count -eq 0) {
        throw "Source icon ($($srcImg.Width)x$($srcImg.Height)) is too small to generate any ICO frames without upscaling."
    }
    $frames = @()
    foreach ($s in $icoSizes) {
        $useDib = ($s -lt 256)
        $frames += ,(New-ResizedFrame -Size $s -AsIcoDib:$useDib)
    }

    $icoPath = Join-Path $resolvedOut "icon.ico"
    $fs = [System.IO.File]::Create($icoPath)
    $bw = New-Object System.IO.BinaryWriter($fs)
    try {
        # ICONDIR header: reserved(0), type(1=icon), count
        $bw.Write([uint16]0)
        $bw.Write([uint16]1)
        $bw.Write([uint16]$icoSizes.Count)

        $offset = 6 + 16 * $icoSizes.Count
        for ($i = 0; $i -lt $icoSizes.Count; $i++) {
            $sz = $icoSizes[$i]
            $data = $frames[$i]
            $dimByte = if ($sz -ge 256) { [byte]0 } else { [byte]$sz }
            $bw.Write($dimByte)            # width
            $bw.Write($dimByte)            # height
            $bw.Write([byte]0)             # color count
            $bw.Write([byte]0)             # reserved
            $bw.Write([uint16]1)           # planes
            $bw.Write([uint16]32)          # bpp
            $bw.Write([uint32]$data.Length)
            $bw.Write([uint32]$offset)
            $offset += $data.Length
        }
        foreach ($data in $frames) {
            $bw.Write([byte[]]$data)
        }
    } finally {
        $bw.Dispose()
        $fs.Dispose()
    }
    Write-Output "Generated $icoPath ($($icoSizes -join ', ') px)"

    $pngTargets = @(
        @{ Size = 32; Name = "32x32.png" },
        @{ Size = 128; Name = "128x128.png" },
        @{ Size = 512; Name = "icon.png" }
    )
    foreach ($target in $pngTargets) {
        $sz = $target.Size
        $outPath = Join-Path $resolvedOut $target.Name
        if ($srcImg.Width -ge $sz -and $srcImg.Height -ge $sz) {
            [System.IO.File]::WriteAllBytes($outPath, (New-ResizedFrame -Size $sz))
            Write-Output "Generated $outPath (${sz}x${sz})"
        } elseif ($target.Name -eq "icon.png" -and $srcImg.Width -ge 256 -and $srcImg.Height -ge 256) {
            [System.IO.File]::WriteAllBytes($outPath, (New-ResizedFrame -Size 256))
            Write-Output "Generated $outPath (256x256; source < 512x512, skipped upscaling)"
        } else {
            Write-Warning "Skipping $($target.Name) to avoid upscaling ($($srcImg.Width)x$($srcImg.Height) < ${sz}x${sz})."
        }
    }

    if ($EmitLinuxPng) {
        $linuxSizes = @(512, 256, 128)
        foreach ($ls in $linuxSizes) {
            if ($srcImg.Width -ge $ls -and $srcImg.Height -ge $ls) {
                $pngPath = Join-Path $resolvedOut "icon-$ls.png"
                [System.IO.File]::WriteAllBytes($pngPath, (New-ResizedFrame -Size $ls))
                Write-Output "Generated $pngPath (${ls}x${ls})"
            } else {
                Write-Warning "Skipping icon-$ls.png to avoid upscaling ($($srcImg.Width)x$($srcImg.Height) < ${ls}x${ls})."
            }
        }
    }
} finally {
    $srcImg.Dispose()
    $srcStream.Dispose()
}
