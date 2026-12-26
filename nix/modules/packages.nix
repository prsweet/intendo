{ inputs, ... }:
{
  perSystem =
    {
      pkgs,
      lib,
      system,
      ...
    }:
    let
      mkIntendo = import ../toolchain.nix { inherit inputs; };
      intendo-editor = mkIntendo pkgs;
    in
    {
      packages = {
        default = intendo-editor;
        debug = intendo-editor.override { profile = "dev"; };
      };
    }
    // lib.optionalAttrs (lib.hasSuffix "linux" system) {
      checks = {
        a11y-test = import ../tests/a11y.nix {
          inherit pkgs inputs;
        };
      } // import ../tests/sandboxing { inherit pkgs inputs; };
    };
}
