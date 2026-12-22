#!/usr/bin/env bash
# Installs musl where static-php-cli expects it. The tool would do this itself,
# but only from musl.libc.org, which is not always reachable.
set -euo pipefail

version=1.2.5
sha256=a9a118bbe84d8764da0ea0d28b3ab3fae8477fc7e4085d90102b8596fc7c75e4
patches="$(cd "$(dirname "$0")/patches" && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
cd "$work"

for url in "https://sources.buildroot.net/musl/musl-$version.tar.gz" "https://musl.libc.org/releases/musl-$version.tar.gz"; do
  if curl -fsSL --connect-timeout 20 --max-time 120 --retry 2 -o musl.tar.gz "$url" \
    && echo "$sha256  musl.tar.gz" | sha256sum -c -; then
    break
  fi
  rm -f musl.tar.gz
done
[ -f musl.tar.gz ] || { echo "musl could not be downloaded" >&2; exit 1; }

tar -xzf musl.tar.gz
cd "musl-$version"
for patch in "$patches"/musl-"$version"_*.patch; do
  patch -p1 < "$patch"
done
CC=gcc ./configure --disable-gcc-wrapper
make -j"$(nproc)"
${MUSL_INSTALL:-sudo make install}
