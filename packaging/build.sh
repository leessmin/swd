#!/usr/bin/env bash
set -euo pipefail

distro=${1:?expected arch, debian, or el9}
version=${2:?expected Cargo package version}
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]
project=$PWD
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
payload=$work/payload
export CARGO_TARGET_DIR=$work/target
export CARGO_PROFILE_RELEASE_STRIP=symbols

case $distro in
    arch)
        pacman -Syu --noconfirm --needed ca-certificates curl
        ;;
    debian)
        apt-get update
        apt-get install -y --no-install-recommends ca-certificates curl gcc libc6-dev dpkg-dev
        ;;
    el9)
        dnf install -y ca-certificates curl-minimal gcc rpm-build
        ;;
    *)
        echo "Unknown distribution: $distro" >&2
        exit 1
        ;;
esac

curl --proto '=https' --tlsv1.2 -fsSL https://sh.rustup.rs |
    sh -s -- -y --profile minimal --default-toolchain stable --no-modify-path
"$HOME/.cargo/bin/cargo" build --release --locked

install -Dm755 "$CARGO_TARGET_DIR/release/swd" "$payload/usr/bin/swd"
install -Dm644 -t "$payload/usr/share/doc/swd" README.md README.zh-CN.md
license_dir=usr/share/licenses/swd
if [[ $distro == debian ]]; then
    license_dir=usr/share/doc/swd/licenses
fi
install -Dm644 -t "$payload/$license_dir" web/vendor/*.LICENSE

case $distro in
    arch)
        install -m644 packaging/PKGBUILD "$work/PKGBUILD"
        useradd --no-create-home --home-dir "$work" builder
        chown builder:builder "$work"
        (
            cd "$work"
            runuser -u builder -- env VERSION="$version" makepkg --nodeps --noconfirm
        )
        package=$work/swd-$version-1-x86_64.pkg.tar.zst
        pacman -U --noconfirm "$package"
        ;;
    debian)
        mkdir -p "$work/debian" "$payload/DEBIAN"
        cat > "$work/debian/control" <<CONTROL
Source: swd
Section: utils
Priority: optional
Maintainer: swd contributors <leessmin@users.noreply.github.com>

Package: swd
Architecture: any
Description: Shared Linux terminal sessions
CONTROL
        dependencies=$(cd "$work" && dpkg-shlibdeps -O "$payload/usr/bin/swd")
        cat > "$payload/DEBIAN/control" <<CONTROL
Package: swd
Version: $version
Architecture: amd64
Maintainer: swd contributors <leessmin@users.noreply.github.com>
Section: utils
Priority: optional
Depends: ${dependencies#shlibs:Depends=}
Homepage: https://github.com/leessmin/swd
Description: Shared Linux terminal sessions
 Run a background terminal session and reconnect from a local
 terminal or a browser.
CONTROL
        package=$work/swd_${version}_amd64.deb
        dpkg-deb --root-owner-group --build "$payload" "$package"
        dpkg -i "$package"
        ;;
    el9)
        mkdir -p "$work/rpm/SOURCES"
        tar -cf "$work/rpm/SOURCES/payload.tar" -C "$payload" usr
        rpmbuild -bb --define "_topdir $work/rpm" \
            --define "swd_version $version" --define 'dist .el9' \
            --define 'debug_package %{nil}' "$project/packaging/swd.spec"
        package=$work/rpm/RPMS/x86_64/swd-$version-1.el9.x86_64.rpm
        rpm -i "$package"
        ;;
esac

[[ $(/usr/bin/swd --version) == "swd $version" ]]
install -m644 "$package" /dist/
