# The program, its units and an example of its settings. It is installed apart
# from a service release: neither replaces or restarts the other.
{ lib, buildNpmPackage, importNpmLock, fetchurl, nodejs_24, bun }:
let
  inherit (lib) fileset;
  sdk = (lib.importJSON ./package-lock.json).packages."node_modules/torres";
in buildNpmPackage {
  pname = "matrix-next-translator";
  version = "1";
  src = fileset.toSource {
    root = ../.;
    fileset = fileset.unions [
      ./package.json ./package-lock.json ./tsconfig.json ../tsconfig.json
      ./documents.ts ./main.ts ./sdk.ts ./server.ts ./settings.ts ./fake-openai.ts
      ./wiki.md ./settings.example.json ./README.md
      ./matrix-next-translator.service ./matrix-next-translator.socket
      (fileset.fileFilter (file: lib.hasSuffix ".generated.ts" file.name) ../contract)
      (fileset.fileFilter (file: lib.hasSuffix ".generated.ts" file.name) ../crates/service/preferences)
      (fileset.maybeMissing ../contract/strict-json.ts)
    ];
  };
  sourceRoot = "source/translator";
  nodejs = nodejs_24;
  npmDeps = importNpmLock {
    npmRoot = ./.;
    # npm takes a file for a packed one only by its name.
    packageSourceOverrides."node_modules/torres" = fetchurl {
      name = "torres.tgz";
      url = sdk.resolved;
      hash = sdk.integrity;
    };
  };
  npmConfigHook = importNpmLock.npmConfigHook;
  nativeBuildInputs = [ bun ];
  buildPhase = ''
    runHook preBuild
    node_modules/.bin/tsc -p tsconfig.json
    bun build --target node --outfile main.js main.ts
    bun build --target node --outfile fake-openai.js fake-openai.ts
    runHook postBuild
  '';
  installPhase = ''
    runHook preInstall
    program=$out/lib/translator
    share=$out/share/matrix-next-translator
    units=$out/lib/systemd/system
    mkdir -p "$program" "$share/licenses" "$units" "$out/lib/sysusers.d"
    cp main.js wiki.md "$program/"
    cp README.md "$share/"
    # A stand-in for the provider, for rehearsals on loopback.
    cp fake-openai.js "$share/"
    substitute settings.example.json "$share/settings.example.json" --replace-fail @out@ "$out"
    for name in torres @lezer/common @lezer/markdown; do
      cp "node_modules/$name/LICENSE" "$share/licenses/''${name//\//-}"
    done
    echo 'u matrix-next-translator - "Matrix document translator" /var/lib/matrix-next-translator' \
      >"$out/lib/sysusers.d/matrix-next-translator.conf"
    cp matrix-next-translator.socket "$units/"
    substitute matrix-next-translator.service "$units/matrix-next-translator.service" \
      --replace-fail @node@ ${nodejs_24} --replace-fail @out@ "$out"
    runHook postInstall
  '';
  dontFixup = true;
}
