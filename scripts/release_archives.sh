# What the package repositories share: reading the published release archives.
# Sourced, not run.

fail() { printf '[error] %s\n' "$1" >&2; exit 1; }

# The version a release tag names.
version_of() {
    [[ "$1" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail "not a release tag: $1"
    echo "${1#v}"
}

rust_target() {
    case "$1" in
        amd64 | x86_64) echo x86_64-unknown-linux-gnu ;;
        arm64 | aarch64) echo aarch64-unknown-linux-gnu ;;
        *) fail "no build for architecture $1" ;;
    esac
}

# Prints the path of a release's archive for an architecture once its checksum
# and its single entry are right.
verified_archive() {
    local release="$1" name expected actual listing
    name="dgxtop-$(basename "$release")-$(rust_target "$2").tar.gz"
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
