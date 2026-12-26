#!/usr/bin/env bash
# Turns published release archives into a signed apt repository.
#
#   APT_SIGNING_KEY_ID=<fingerprint> scripts/build_apt_repository.sh RELEASES OUTPUT
#
# RELEASES holds one directory per release tag (v2.7.0/, ...), each with the
# release's two .tar.gz archives and its SHA256SUMS. OUTPUT must not exist; it
# becomes the web root. The signing key is taken from the current GNUPGHOME.
#
# The whole repository is rebuilt from the releases each time, so nothing but
# the GitHub releases has to be stored. The archives are only unpacked: the
# binaries inside are never run. Needs dpkg-deb, apt-ftparchive (apt-utils), gpg.
set -euo pipefail

BASE_URL="${BASE_URL:-https://dennysora.github.io/dgxtop}"
SUITE="stable"
COMPONENT="main"
ARCHITECTURES=(amd64 arm64)
# Only SHA-256: apt asks for by-hash files of the strongest hash listed.
HASHES=(-o APT::FTPArchive::MD5=false -o APT::FTPArchive::SHA1=false -o APT::FTPArchive::SHA512=false)
KEYRING="dgxtop-archive-keyring.gpg"
LICENSE_FILE="$(cd "$(dirname "$0")/.." && pwd)/LICENSE"
# A published file must be readable by the web server whatever the umask.
umask 022

fail() { printf '[error] %s\n' "$1" >&2; exit 1; }

rust_target() {
    case "$1" in
        amd64) echo x86_64-unknown-linux-gnu ;;
        arm64) echo aarch64-unknown-linux-gnu ;;
        *) fail "no build for architecture $1" ;;
    esac
}

# Prints the archive's path once its checksum and its single entry are right.
verified_archive() {
    local release="$1" name="$2" expected actual listing
    [ -f "${release}/${name}" ] || fail "missing ${release}/${name}"
    expected="$(awk -v file="$name" '$2 == file || $2 == "*" file { print $1 }' "${release}/SHA256SUMS")"
    [ -n "$expected" ] || fail "SHA256SUMS has no entry for ${name}"
    actual="$(sha256sum "${release}/${name}" | awk '{ print $1 }')"
    [ "$expected" = "$actual" ] || fail "checksum mismatch for ${name}"
    listing="$(tar -tzvf "${release}/${name}")" || fail "${name} is unreadable"
    [[ "$listing" != *$'\n'* && "$listing" == -* && "$listing" == *" dgxtop" ]] \
        || fail "${name} must hold exactly one regular file named dgxtop"
    echo "${release}/${name}"
}

build_package() {
    local release="$1" architecture="$2" tag version archive root documentation
    tag="$(basename "$release")"
    [[ "$tag" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail "not a release tag: ${tag}"
    version="${tag#v}"
    archive="$(verified_archive "$release" "dgxtop-${tag}-$(rust_target "$architecture").tar.gz")"

    root="${STAGING}/${version}_${architecture}"
    documentation="${root}/usr/share/doc/dgxtop"
    install -d "${root}/DEBIAN" "${root}/usr/bin" "$documentation"
    tar -xzf "$archive" -C "${root}/usr/bin" --no-same-owner dgxtop
    chmod 0755 "${root}/usr/bin/dgxtop"
    {
        printf 'Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/\n'
        printf 'Upstream-Name: dgxtop\nSource: https://github.com/DennySORA/dgxtop\n\n'
        printf 'Files: *\nCopyright: DennySORA\nLicense: Apache-2.0\n'
        sed 's/^[[:space:]]*$/./; s/^/ /' "$LICENSE_FILE"
    } > "${documentation}/copyright"
    # release.yml holds the builds to glibc 2.34, the version named here.
    cat > "${root}/DEBIAN/control" <<CONTROL
Package: dgxtop
Version: ${version}
Architecture: ${architecture}
Maintainer: DennySORA <DennySORA@users.noreply.github.com>
Installed-Size: $(du -k --apparent-size -s "${root}/usr" | cut -f1)
Depends: libc6 (>= 2.34), libgcc-s1
Section: utils
Priority: optional
Homepage: https://github.com/DennySORA/dgxtop
Description: terminal monitor for NVIDIA GPUs and DGX Spark
 Shows every GPU with its memory by process, and keeps a record of each GPU
 job and of the whole machine. GPU metrics need the NVIDIA driver; without
 it, CPU, memory, disks and network still work.
CONTROL
    # The binary's own time stamp makes a rebuilt package identical.
    SOURCE_DATE_EPOCH="$(stat -c %Y "${root}/usr/bin/dgxtop")" \
        dpkg-deb --root-owner-group -Zxz --build "$root" \
        "${POOL}/dgxtop_${version}_${architecture}.deb"
}

write_indexes() {
    local architecture directory index
    cd "$OUTPUT"
    for architecture in "${ARCHITECTURES[@]}"; do
        directory="dists/${SUITE}/${COMPONENT}/binary-${architecture}"
        install -d "${directory}/by-hash/SHA256"
        apt-ftparchive "${HASHES[@]}" --arch "$architecture" packages pool > "${directory}/Packages"
        gzip -9nk "${directory}/Packages"
        # Indexes named by their hash cannot be mixed up with cached old ones.
        for index in Packages Packages.gz; do
            cp "${directory}/${index}" \
                "${directory}/by-hash/SHA256/$(sha256sum "${directory}/${index}" | cut -d' ' -f1)"
        done
    done
    apt-ftparchive "${HASHES[@]}" \
        -o APT::FTPArchive::Release::Origin=dgxtop \
        -o APT::FTPArchive::Release::Label=dgxtop \
        -o APT::FTPArchive::Release::Suite="$SUITE" \
        -o APT::FTPArchive::Release::Codename="$SUITE" \
        -o APT::FTPArchive::Release::Components="$COMPONENT" \
        -o APT::FTPArchive::Release::Architectures="${ARCHITECTURES[*]}" \
        release "dists/${SUITE}" > "${STAGING}/Release"
    { echo 'Acquire-By-Hash: yes'; cat "${STAGING}/Release"; } > "dists/${SUITE}/Release"
}

sign() {
    local release="${OUTPUT}/dists/${SUITE}/Release"
    gpg --batch --yes --local-user "$APT_SIGNING_KEY_ID" --digest-algo SHA512 \
        --clearsign --output "$(dirname "$release")/InRelease" "$release"
    gpg --batch --yes --local-user "$APT_SIGNING_KEY_ID" --digest-algo SHA512 \
        --armor --detach-sign --output "${release}.gpg" "$release"
    gpg --batch --export "$APT_SIGNING_KEY_ID" > "${OUTPUT}/${KEYRING}"
    [ -s "${OUTPUT}/${KEYRING}" ] || fail "no public key for ${APT_SIGNING_KEY_ID}"
}

write_source_entry() {
    cat > "${OUTPUT}/dgxtop.sources" <<SOURCES
Types: deb
URIs: ${BASE_URL}/
Suites: ${SUITE}
Components: ${COMPONENT}
Architectures: ${ARCHITECTURES[*]}
Signed-By: /etc/apt/keyrings/${KEYRING}
SOURCES
}

[ $# -eq 2 ] || fail "usage: build_apt_repository.sh RELEASES OUTPUT"
: "${APT_SIGNING_KEY_ID:?set it to the fingerprint of the signing key}"
[ -s "$LICENSE_FILE" ] || fail "missing ${LICENSE_FILE}"
RELEASES="$(cd "$1" && pwd)"
[ ! -e "$2" ] || fail "$2 exists already"
mkdir -p "$2"
OUTPUT="$(cd "$2" && pwd)"
POOL="${OUTPUT}/pool/${COMPONENT}/d/dgxtop"
STAGING="$(mktemp -d)"
trap 'rm -rf -- "${STAGING:?}"' EXIT

install -d "$POOL"
built=0
for release in "$RELEASES"/v*/; do
    [ -d "$release" ] || continue
    for architecture in "${ARCHITECTURES[@]}"; do
        build_package "${release%/}" "$architecture"
    done
    built=$((built + 1))
done
[ "$built" -gt 0 ] || fail "no releases in ${RELEASES}"
write_indexes
sign
write_source_entry
echo "apt repository with ${built} release(s) in ${OUTPUT}"
