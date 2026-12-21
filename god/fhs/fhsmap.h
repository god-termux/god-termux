#pragma once
#include <limits.h>
#include <string.h>
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>
#include <fcntl.h>
#include <sys/syscall.h>
#include <time.h>
#ifndef PFX
#define PFX  "/data/data/com.termux/files/usr"
#endif
#define FHS_DIR PFX "/libexec/god-fhs"
#define ARCH_ROOT PFX "/arch"
#define ARCH_RUNTIME PFX "/var/lib/garch/runtime"
#define ARCH_LDSO ARCH_RUNTIME "/ld-linux-aarch64.so.1"
// garch and package hooks select their tree before exec. Reads and writes
// in the resulting process keep the same root for its entire lifetime.
static int fhs_arch;
__attribute__((constructor)) static void fhs_arch_init(void) {
  const char* mode = getenv("FHS_ARCH");
  fhs_arch = mode && mode[0] == '1' && !mode[1];
}
static int fhs_arch_mode(void) { return fhs_arch; }
static int rexists(const char* p) {
#ifdef FHS_BIONIC_FAST
  if (fhs_fast_active()) return FHS_TAGGED(SYS_faccessat, AT_FDCWD, p, F_OK, 0, 0) == 0;
#endif
  return syscall(SYS_faccessat, AT_FDCWD, p, F_OK, 0) == 0;
}
static int pre(const char* p, const char* pf) { size_t n = strlen(pf); return !strncmp(p, pf, n) && (p[n] == '/' || p[n] == 0); }

// Only these namespaces can be remapped.
static int fhs_scope(const char* p) {
  switch (p[1]) {
    case 'u': return pre(p, "/usr");
    case 'b': return pre(p, "/bin");
    case 's': return pre(p, "/sbin");
    case 'l': return pre(p, "/lib") || pre(p, "/lib64");
    case 'e': return pre(p, "/etc");
    case 't': return pre(p, "/tmp");
    case 'v': return pre(p, "/var");
    case 'o': return pre(p, "/opt");
    default: return 0;
  }
}


static int fhs_trace = -1;
static void fhs_tr(const char* a, const char* b) { char m[2 * PATH_MAX + 32]; int n = snprintf(m, sizeof m, "fhs: %s -> %s\n", a, b ? b : "(unchanged)"); syscall(SYS_write, 2, m, n); }
// bionic's getpwnam/getgrnam/getpwuid open exactly these two files with O_NOFOLLOW for every name that is not a built-in Android id.
// It cannot use the mapped account files: every line is rejected ("without required prefix") and logged to logd, two more
// intercepted calls per line, on every lookup (measured: 240 intercepts per file unpacked). Such an open is not translated.
// FHS_SUP_ACCT=1 restores the translation.
static int fhs_acct_open(const char* path, int flags) {
  return (flags & (O_NOFOLLOW | O_ACCMODE | O_CREAT)) == O_NOFOLLOW && (!strcmp(path, "/etc/passwd") || !strcmp(path, "/etc/group")) && !getenv("FHS_SUP_ACCT");
}
static const char* fmap_i(const char* in, char* out);
static const char* fmap(const char* in, char* out) {
  const char* r = fmap_i(in, out);
  if (fhs_trace < 0) fhs_trace = getenv("FHS_TRACE") != 0;
  if (fhs_trace && in && in[0] == '/') fhs_tr(in, r == in ? 0 : r);
  return r;
}
static const char* fmap_i(const char* in, char* out) {
  if (!in || in[0] != '/') return in;
  // There is only one destination per path. Reads and writes map identically
  // without checking disk, caching missing files or consulting another tree.
  const char* root = PFX;
  size_t prefix_len = sizeof(PFX) - 1;
  const char* tail = in;
  if (fhs_arch_mode()) {
    if (!fhs_scope(in) && in[1] && !pre(in, "/run") && !pre(in, "/srv")) return in;
    root = ARCH_ROOT;
    prefix_len = sizeof(ARCH_ROOT) - 1;
  } else {
    if (!fhs_scope(in)) return in;
    if (in[1] == 'u') tail += 4;  // /usr is the Termux prefix
    if (pre(tail, "/sbin") || pre(tail, "/lib64")) {
      int bin = tail[1] == 's';
      root = bin ? PFX "/bin" : PFX "/lib";
      prefix_len += 4;
      tail += bin ? 5 : 6;
    }
  }
  size_t len = strlen(tail);
  if (len >= PATH_MAX - prefix_len) { out[0] = 0; return out; }
  memcpy(out, root, prefix_len);
  memcpy(out + prefix_len, tail, len + 1);
  return out;
}
