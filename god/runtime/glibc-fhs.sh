# glibc-fhs: transparent glibc exec + FHS path emulation. Disable: export FHS_OFF=1 (or delete this file).
# The shim is only enabled if its files match the SHA-256 sums recorded at install time.
# Keep the shim before termux-exec even when a login script changed the order.
# Parse both linker separators without globbing or changing the caller's IFS.
god_fhs_set_preload() {
  local rest="${LD_PRELOAD-}" libs="$1" item
  while [ -n "$rest" ]; do
    item=${rest%%[: ]*}
    rest=${rest#"$item"}
    rest=${rest#?}
    case "$item" in
      ""|libfhs-bionic.so|*/libfhs-bionic.so|libfhs-glibc.so|*/libfhs-glibc.so) continue ;;
    esac
    libs=${libs:+$libs:}$item
  done
  if [ -n "$libs" ]; then export LD_PRELOAD="$libs"; else unset LD_PRELOAD; fi
}
if [ "${FHS_OFF-}" = 1 ] || [ -f "$HOME/.termux/fhs.off" ] || [ ! -f "$PREFIX/glibc/shim/.ok" ]; then
  god_fhs_set_preload ""
else
  if (cd "$PREFIX/glibc/shim" && sha256sum -c --quiet SHA256SUMS >/dev/null 2>&1); then
    god_fhs_set_preload "$PREFIX/glibc/shim/libfhs-bionic.so"
    # the shell itself must carry the shim too: re-exec once (interactive login shells only)
    if [ -n "${BASH-}" ] && [ -z "${FHS_REEXEC-}" ] && [ -t 0 ] && case $- in *i*) true;; *) false;; esac \
       && case "$(< "/proc/$$/maps")" in *libfhs-bionic*) false;; *) true;; esac 2>/dev/null; then
      export FHS_REEXEC=1
      exec -a "-bash" "$BASH"
    fi
  else
    god_fhs_set_preload ""
    echo "glibc-fhs: shim checksum mismatch. Restart the app to restore the runtime." >&2
  fi
fi
unset -f god_fhs_set_preload

# Debian (arm64) tree installed with ddpkg
case ":$PATH:" in *:"$PREFIX/debian/usr/bin":*) ;; *) export PATH="$PATH:$PREFIX/debian/usr/bin:$PREFIX/debian/usr/games:$PREFIX/debian/bin" ;; esac
