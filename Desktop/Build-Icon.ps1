# Rasterize the polygon crest at each Windows icon size without external tools.
param([Parameter(Mandatory)][string]$OutDir)
$ErrorActionPreference='Stop'
Add-Type -AssemblyName System.Drawing
[xml]$crest=Get-Content -LiteralPath "$PSScriptRoot/crest.svg" -Raw
$sizes=16,20,24,32,40,48,64,128,256
$ico=[IO.BinaryWriter]::new([IO.File]::Create("$OutDir/crest.ico"))
try {
    $ico.Write([uint16]0)
    $ico.Write([uint16]1)
    $ico.Write([uint16]$sizes.Count)
    $offset=6+16*$sizes.Count
    foreach($n in $sizes){
        $image=[Drawing.Bitmap]::new($n,$n)
        $g=[Drawing.Graphics]::FromImage($image)
        $g.SmoothingMode='AntiAlias'
        $g.PixelOffsetMode='Half'
        $g.ScaleTransform($n/64,$n/64)
        foreach($p in $crest.svg.polygon){
            $points=[Drawing.PointF[]]@($p.points.Split(' ')|ForEach-Object {
                $x,$y=$_.Split(',')
                [Drawing.PointF]::new([single]$x,[single]$y)
            })
            $brush=[Drawing.SolidBrush]::new([Drawing.ColorTranslator]::FromHtml($p.fill))
            $g.FillPolygon($brush,$points)
            $brush.Dispose()
        }
        $g.Dispose()
        $memory=[IO.MemoryStream]::new()
        $image.Save($memory,[Drawing.Imaging.ImageFormat]::Png)
        $image.Dispose()
        $ico.Write([byte]($n%256))
        $ico.Write([byte]($n%256))
        $ico.Write([uint16]0)
        $ico.Write([uint16]1)
        $ico.Write([uint16]32)
        $ico.Write([int]$memory.Length)
        $ico.Write([int]$offset)
        $pos=$ico.BaseStream.Position
        $ico.BaseStream.Position=$offset
        $ico.Write($memory.ToArray())
        $offset+=$memory.Length
        $memory.Dispose()
        $ico.BaseStream.Position=$pos
    }
}finally{$ico.Dispose()}
$rc=Get-Command rc.exe -ErrorAction SilentlyContinue |Select-Object -First 1 -ExpandProperty Source
if(!$rc){
    $rc=Get-ChildItem -Path 'C:/Program Files (x86)/Windows Kits/10/bin/*/x64/rc.exe' |
        Sort-Object FullName -Descending |Select-Object -First 1 -ExpandProperty FullName
}
if(!$rc){throw 'Install Windows SDK resource tools.'}
Set-Location -LiteralPath $OutDir
'101 ICON "crest.ico"'|Set-Content -LiteralPath crest.rc -Encoding ascii
& $rc /nologo /fo crest.res crest.rc
if($LASTEXITCODE){throw 'Cannot compile the Windows icon.'}
