# Signs the release exe description for PixelPerch's updater.
# The private key comes from the PIXELPERCH_UPDATE_KEY secret (CNG ECC private blob, base64).
param(
    [Parameter(Mandatory)][string]$Exe,
    [Parameter(Mandatory)][string]$Version,
    [Parameter(Mandatory)][string]$Out,
    [string]$KeyBlob
)
$ErrorActionPreference = 'Stop'
if (-not $KeyBlob) { $KeyBlob = $env:PIXELPERCH_UPDATE_KEY }
if (-not $KeyBlob) { throw 'No update signing key (set PIXELPERCH_UPDATE_KEY).' }
$blob = [Convert]::FromBase64String($KeyBlob)
$key = [Security.Cryptography.CngKey]::Import($blob, [Security.Cryptography.CngKeyBlobFormat]::EccPrivateBlob)
$ecdsa = New-Object Security.Cryptography.ECDsaCng($key)
$ecdsa.HashAlgorithm = [Security.Cryptography.CngAlgorithm]::Sha256
$size = (Get-Item $Exe).Length
$hash = (Get-FileHash $Exe -Algorithm SHA256).Hash.ToLowerInvariant()
$text = [Text.Encoding]::UTF8.GetBytes("PixelPerch update`n$Version`n$size`n$hash")
$signature = (($ecdsa.SignData($text) | ForEach-Object { $_.ToString('x2') }) -join '')
[IO.File]::WriteAllText($Out, "{`"version`":`"$Version`",`"size`":$size,`"sha256`":`"$hash`",`"signature`":`"$signature`"}`n")
"Signed $Version ($size bytes) -> $Out"
