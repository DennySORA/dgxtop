#!/usr/bin/env bash
# Turns published release archives into a signed repository for dnf, yum and
# zypper, beside the one for apt.
#
#   SIGNING_KEY_ID=<fingerprint> scripts/build_rpm_repository.sh RELEASES SITE
#
# RELEASES is what build_apt_repository.sh takes. SITE is the web root; its
# folder rpm/ must not exist. The signing key is taken from the current
# GNUPGHOME. The binaries are never run. Needs rpmbuild and rpmsign (rpm),
# createrepo_c and gpg.
set -euo pipefail

BASE_URL="${BASE_URL:-https://dennysora.github.io/dgxtop}"
ARCHITECTURES=(x86_64 aarch64)
LICENSE_FILE="$(cd "$(dirname "$0")/.." && pwd)/LICENSE"
umask 022

# shellcheck source=scripts/release_archives.sh
source "$(dirname "$0")/release_archives.sh"

build_package() {
    local release="$1" architecture="$2" version archive root
    version="$(version_of "$(basename "$release")")"
    archive="$(verified_archive "$release" "$architecture")"
    root="${STAGING}/${version}_${architecture}"
    install -d "${root}/SOURCES"
    tar -xzf "$archive" -C "${root}/SOURCES" --no-same-owner dgxtop
    cp "$LICENSE_FILE" "${root}/SOURCES/LICENSE"
    # The binary is packed as it was released: not stripped, no debug package.
    # What it needs of glibc is read from it by rpmbuild.
    cat > "${root}/dgxtop.spec" <<SPEC
%global debug_package %{nil}
%global __os_install_post %{nil}
%global _build_id_links none
Name: dgxtop
Version: ${version}
Release: 1
Summary: Terminal monitor for NVIDIA GPUs and DGX Spark
License: Apache-2.0
URL: https://github.com/DennySORA/dgxtop
Vendor: DennySORA
Packager: DennySORA <DennySORA@users.noreply.github.com>
%description
Shows every GPU with its memory by process, and keeps a record of each GPU
job and of the whole machine. GPU metrics need the NVIDIA driver; without
it, CPU, memory, disks and network still work.
%install
install -D -m 0755 %{_sourcedir}/dgxtop %{buildroot}/usr/bin/dgxtop
install -D -m 0644 %{_sourcedir}/LICENSE %{buildroot}/usr/share/licenses/dgxtop/LICENSE
%files
/usr/bin/dgxtop
%dir /usr/share/licenses/dgxtop
%license /usr/share/licenses/dgxtop/LICENSE
SPEC
    # The binary's own time stamp stands for the time of the build.
    SOURCE_DATE_EPOCH="$(stat -c %Y "${root}/SOURCES/dgxtop")" \
        rpmbuild -bb --quiet --target "${architecture}-linux" \
        --define "_topdir ${root}" --define "_dbpath ${STAGING}/db" --define "_rpmdir ${root}/RPMS" \
        --define "_rpmfilename dgxtop-${version}-1.${architecture}.rpm" \
        --define "_binary_payload w19.zstdio" \
        --define "use_source_date_epoch_as_buildtime 1" --define "_buildhost dgxtop" \
        "${root}/dgxtop.spec"
    rpmsign --define "_dbpath ${STAGING}/db" --define "_gpg_name ${SIGNING_KEY_ID}" --define "_gpg_digest_algo sha256" \
        --addsign "${root}/RPMS/dgxtop-${version}-1.${architecture}.rpm" > /dev/null
    cp "${root}/RPMS/dgxtop-${version}-1.${architecture}.rpm" "${OUTPUT}/${architecture}/"
}

[ $# -eq 2 ] || fail "usage: build_rpm_repository.sh RELEASES SITE"
: "${SIGNING_KEY_ID:?set it to the fingerprint of the signing key}"
[ -s "$LICENSE_FILE" ] || fail "missing ${LICENSE_FILE}"
RELEASES="$(cd "$1" && pwd)"
SITE="$(cd "$2" && pwd)"
OUTPUT="${SITE}/rpm"
[ ! -e "$OUTPUT" ] || fail "${OUTPUT} exists already"
STAGING="$(mktemp -d)"
trap 'rm -rf -- "${STAGING:?}"' EXIT
# A database of its own: the system's may be missing or closed to this user.
rpm --dbpath "${STAGING}/db" --initdb

built=0
for architecture in "${ARCHITECTURES[@]}"; do
    install -d "${OUTPUT}/${architecture}"
    for release in "$RELEASES"/v*/; do
        [ -d "$release" ] || continue
        build_package "${release%/}" "$architecture"
        built=$((built + 1))
    done
    createrepo_c --quiet --checksum sha256 --general-compress-type gz "${OUTPUT}/${architecture}"
    gpg --batch --yes --local-user "$SIGNING_KEY_ID" --digest-algo SHA512 \
        --armor --detach-sign "${OUTPUT}/${architecture}/repodata/repomd.xml"
done
[ "$built" -gt 0 ] || fail "no releases in ${RELEASES}"
gpg --batch --armor --export "$SIGNING_KEY_ID" > "${OUTPUT}/dgxtop.asc"
[ -s "${OUTPUT}/dgxtop.asc" ] || fail "no public key for ${SIGNING_KEY_ID}"
# \$basearch is for dnf and zypper to fill in.
cat > "${SITE}/dgxtop.repo" <<REPO
[dgxtop]
name=dgxtop
baseurl=${BASE_URL}/rpm/\$basearch/
enabled=1
gpgcheck=1
repo_gpgcheck=1
gpgkey=${BASE_URL}/rpm/dgxtop.asc
REPO
echo "rpm repository with ${built} package(s) in ${OUTPUT}"
