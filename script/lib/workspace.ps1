
function ParseIntendoWorkspace {
    $metadata = cargo metadata --no-deps --offline | ConvertFrom-Json
    $env:INTENDO_WORKSPACE = $metadata.workspace_root
    $env:RELEASE_VERSION = $metadata.packages | Where-Object { $_.name -eq "intendo" } | Select-Object -ExpandProperty version
}
