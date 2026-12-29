#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")"

if [ "$EUID" -eq 0 ]; then
    echo "Run this build as your normal user, without sudo." >&2
    exit 1
fi
for tool in cargo tar rpmbuild rpmspec; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        echo "Missing build tool: $tool. See README.md for dependencies." >&2
        exit 1
    fi
done

SPEC="apple-watch-unlock.spec"
TOPDIR="$PWD/rpmbuild"
NAME_VERSION="$(rpmspec -q --srpm --qf '%{NAME}-%{VERSION}' "$SPEC")"
mkdir -p "$TOPDIR/SOURCES"
cargo vendor --locked "$TOPDIR/vendor" > "$TOPDIR/vendor-config.toml"
tar -czf "$TOPDIR/SOURCES/$NAME_VERSION.tar.gz" \
    --transform="s,^,$NAME_VERSION/," \
    Cargo.toml Cargo.lock LICENSE README.md apple-watch-unlock.service apple-watch-unlock.cfg \
    build-rpm.sh "$SPEC" src gnome-extension tests
tar -czf "$TOPDIR/SOURCES/$NAME_VERSION-vendor.tar.gz" -C "$TOPDIR" vendor
rpmbuild -ba --define "_topdir $TOPDIR" "$SPEC"
printf '\nBinary RPM: %s/RPMS/\nSource RPM: %s/SRPMS/\n' "$TOPDIR" "$TOPDIR"
