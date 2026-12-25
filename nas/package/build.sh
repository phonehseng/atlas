#!/bin/bash
# builds the release for linux: dist/Atlas-linux.tar.gz with atlas ready made for x86-64 and arm64, and its checksum.
# needs docker and git. the same commit gives the same file, as long as the compiler's image is the same
#
#   nas/package/build.sh
#   CPUS=8 nas/package/build.sh     more of the processor than the usual four cores
set -euo pipefail
cd "$(dirname "$0")/../.."
name=Atlas-linux.tar.gz
version=$(sed -n 's/^version = "\(.*\)"/\1/p' server/Cargo.toml | head -1)-$(git rev-parse --short=10 HEAD)
if [ -n "$(git status --porcelain -- nas server native/src LICENSE)" ]; then
    echo "There are changes that aren't committed, so this is only good for trying it out."
    version=$version-changed-$(date +%s)
fi

work=dist/linux
rm -rf "$work"
mkdir -p "$work/atlas/program" "$work/tools"
# zig is a c compiler for both processors, which the database inside atlas needs. the build runs as whoever started this
cat > "$work/Dockerfile" <<'END'
FROM rust:1-alpine
RUN apk add --no-cache musl-dev zig cargo-zigbuild
RUN rustup target add x86_64-unknown-linux-musl aarch64-unknown-linux-musl
END
docker build -t atlas-package - < "$work/Dockerfile"
docker run --rm --cpus "${CPUS:-4}" --cpu-shares 256 --user "$(id -u):$(id -g)" \
    -v "$PWD:/atlas:ro" -v "$PWD/$work/tools:/tools" -w /atlas/server \
    -e CARGO_HOME=/tools/cargo -e CARGO_TARGET_DIR=/tools/target -e HOME=/tools \
    atlas-package cargo zigbuild --release --locked --target x86_64-unknown-linux-musl --target aarch64-unknown-linux-musl
for one in x86_64:amd64 aarch64:arm64; do
    install -D -m 755 "$work/tools/target/${one%:*}-unknown-linux-musl/release/atlas-server" "$work/atlas/program/${one#*:}/atlas-server"
done

for file in install.sh update.sh uninstall.sh login.sh connect.py jellyfin.py calm.py; do
    install -m 755 "nas/$file" "$work/atlas/$file"
done
install -m 644 nas/parts.sh LICENSE "$work/atlas/"
echo "$version" > "$work/atlas/version"
# from git, docker builds atlas itself. here it is ready made, and install.sh gives it to docker under this name
awk -v image="atlas-server:$version" '
    $1 == "image:" && $2 == "atlas-server" { print "    image: " image; print "    pull_policy: never"; changed++; next }
    $1 == "build:" { changed++; next }
    { print }
    END { exit changed != 2 }' nas/compose.yaml > "$work/atlas/compose.yaml"
chmod 644 "$work/atlas/compose.yaml" "$work/atlas/version"

tar -C "$work" --sort=name --owner=0 --group=0 --numeric-owner --mtime="@$(git log -1 --format=%ct)" -c atlas | gzip -9n > "dist/$name"
(cd dist && sha256sum "$name" > "$name.sha256" && cat "$name.sha256")
rm -rf "$work"
echo "dist/$name is version $version"
