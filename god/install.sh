#!/data/data/com.termux/files/usr/bin/bash
# build + install shims into $PREFIX/libexec/god-fhs and record SHA-256 sums that profile.d verifies at shell start
set -e; cd "$(dirname "$0")"; mkdir -p build; D=$PREFIX/libexec/god-fhs; mkdir -p $D
clang -shared -fPIC -O2 -o build/libfhs-bionic.so fhs/fhs.c -ldl
PATH=$PREFIX/glibc/bin:$PATH aarch64-linux-gnu-gcc -shared -fPIC -O2 -DGLIBC_BUILD -fuse-ld=bfd -o build/libfhs-glibc.so fhs/fhs.c -ldl
clang -O2 -o build/fhs-run fhs/fhs-run.c
clang -shared -fPIC -O2 -o build/libfhs-nolink.so runtime/nolink.c -ldl
cp build/libfhs-nolink.so build/libfhs-bionic.so build/libfhs-glibc.so build/fhs-run $D/
(cd $D && sha256sum libfhs-bionic.so libfhs-glibc.so libfhs-nolink.so fhs-run > SHA256SUMS && sha256sum --quiet -c SHA256SUMS && touch .ok)
echo "installed + hashed:"; cat $D/SHA256SUMS | cut -c1-16,65-
