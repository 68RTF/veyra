#!/usr/bin/env bash
# Include only the public build inputs and the crates pinned by Cargo.lock.
set -euo pipefail
cd "$(dirname "$0")/.."
version=$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -n 1)
name="veyra-${version:?missing version}"
mkdir -p dist
work=$(mktemp -d dist/.pack-XXXXXXXX)
trap 'rm -rf -- "$work"' EXIT
mkdir -p "$work/$name"/{.cargo,docs,.github}
cp Cargo.toml Cargo.lock README.md README.ru.md CHANGELOG.md CONTRIBUTING.md LICENSE veyra.desktop "$work/$name"
cp docs/{player,lyrics,queue}.png "$work/$name/docs/"
cp --parents src/*.rs src/bin/*.rs src/mpv/*.rs src/style.css assets/*.svg assets/social-preview.png \
  examples/bench_scan.rs scripts/*.sh scripts/package-notices.py \
  packaging/arch/PKGBUILD packaging/licenses/lofty-rs/LICENSE-* \
  .github/workflows/build.yml .github/ISSUE_TEMPLATE/{bug,feature}.yml "$work/$name/"
(
  cd "$work/$name"
  cargo vendor --locked --versioned-dirs vendor > .cargo/config.toml
  cargo metadata --format-version 1 --frozen > /dev/null
)
tar --owner=0 --group=0 --numeric-owner --sort=name --mtime=@0 -C "$work" -czf "$work/archive.tar.gz" "$name"
mv "$work/archive.tar.gz" "dist/$name-source.tar.gz"
