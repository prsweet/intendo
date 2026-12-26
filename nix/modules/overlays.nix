{ inputs, ... }:
{
  flake.overlays.default =
    final: _:
    let
      mkIntendo = import ../toolchain.nix { inherit inputs; };
    in
    {
      intendo-editor = mkIntendo final;
    };
}
