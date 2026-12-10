#!/usr/bin/env sh
# Rebuilds reticle.gfx from Main.hx (needs Haxe 4). The result is committed so building the mod
# doesn't need Haxe. Uncompressed AS3, 1920x1080, pure vector graphics (no embedded fonts).
set -eu
cd "$(dirname "$0")"
haxe -cp . -main Main -swf reticle.swf -swf-version 10 -D swf-header=1920:1080:60:000000 -D no-swf-compress \
  -D swf-script-timeout=5 --macro 'addGlobalMetadata("flash.Boot", "@:build(ReticleBuild.rootFields())", false)' "$@"
python3 -I ../../../../crates/viper/menu/swf2gfx.py reticle.swf reticle.gfx
rm -f reticle.swf
printf 'reticle.gfx: %s bytes, header %s\n' "$(wc -c < reticle.gfx | tr -d ' ')" "$(head -c 3 reticle.gfx)"
