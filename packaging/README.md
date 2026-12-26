# Debian package

`debian/` is the source package meant for Debian's own archive. It differs from
the packages of the GitHub releases: it builds without a network, from the Rust
libraries in Debian unstable, and uses the system's SQLite.

`debian/patches` adapts dgxtop to those libraries. Drop a patch once Debian has
the version upstream asks for. The dependency on `libsqlite3-0 (>= 3.51.3)`
guards the records against a bug of older versions and must stay.

Build it in a clean unstable system:

```bash
mmdebstrap --mode=unshare --variant=buildd unstable sid.tar https://deb.debian.org/debian
git archive --prefix=dgxtop-3.0.0/ v3.0.0 | gzip -9n > dgxtop_3.0.0.orig.tar.gz
tar xzf dgxtop_3.0.0.orig.tar.gz
cp -r packaging/debian dgxtop-3.0.0/debian
(cd dgxtop-3.0.0 && dpkg-source -b .)
sbuild --chroot-mode=unshare -c "$PWD/sid.tar" -d unstable --run-lintian dgxtop_3.0.0-1.dsc
```
