// libfhs: FHS path emulation + transparent glibc exec for Termux. Build twice: -DGLIBC_BUILD (glibc world) / bionic.
#define _GNU_SOURCE
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#include <elf.h>
#include <limits.h>
#include <spawn.h>
#include <sys/syscall.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <dirent.h>
#include <signal.h>

#define LDSO ARCH_LDSO
#define SHIM_G FHS_DIR "/libfhs-glibc.so"
#define SHIM_B FHS_DIR "/libfhs-bionic.so"
extern char** environ;

#define FHS_BIONIC_FAST      // fhsmap.h: path probes use the fast path too (both builds, despite the name)
#include "fhs-fast.h"
// Bionic's next execve is termux-exec when installed, otherwise libc.
// Resolve before any fork. Never send the glibc loader through Android hooks.
static int (*next_execve)(const char*, char* const[], char* const[]);
__attribute__((constructor)) static void fhs_shim_init(void) {
  fhs_fast_init();
#ifndef GLIBC_BUILD
  next_execve = dlsym(RTLD_NEXT, "execve");
#endif
}
#include "fhsmap.h"
// ------------------------------------------------------------------ exec logic
// At most four shebang expansions (four allocations each), then argv/env.
// Borrow caller strings; release only buffers owned by this preparation.
struct prep_mem { void* owned[24]; unsigned count; int chain; char path[PATH_MAX]; };
static void* prep_alloc(struct prep_mem* m, size_t size) {
  if (m->count == sizeof m->owned / sizeof m->owned[0]) { errno = ENOMEM; return NULL; }
  void* p = malloc(size); if (p) m->owned[m->count++] = p;
  return p;
}
static char* prep_dup(struct prep_mem* m, const char* s) {
  size_t n = strlen(s) + 1; char* p = prep_alloc(m, n); if (p) memcpy(p, s, n); return p;
}
static void prep_free(struct prep_mem* m) {
  int e = errno; while (m->count) free(m->owned[--m->count]); errno = e;
}
static int preload_is(const char* token, size_t n, const char* name) {
  size_t len = strlen(name);
  return n >= len && (n == len || token[n-len-1] == '/') && !memcmp(token+n-len, name, len);
}
#define TRE_LIB PFX "/lib/libtermux-exec-ld-preload.so"
#define TRE_LEGACY PFX "/lib/libtermux-exec.so"
#define TRE_MARKER "FHS_TERMUX_EXEC="
static char** envcopy(struct prep_mem* m, char* const* envp, const char* shim, int drop_ldlp, int keep_others) {
  size_t n = 0; const char* oldpre = NULL;
  int restore = 0, to_glibc = !strcmp(shim, SHIM_G);
  if (envp) while (envp[n]) {
    if (!strncmp(envp[n], "LD_PRELOAD=", 11)) oldpre = envp[n] + 11;
    if (!strcmp(envp[n], TRE_MARKER "1")) restore = 1;
    n++;
  }
  // Never preload Bionic code in glibc. Carry only a flag across the boundary,
  // and resolve the library from this build's prefix on the return trip.
  const char* tre_path = NULL;
  if (restore && keep_others && (!oldpre || *oldpre)) {
    if (rexists(TRE_LIB)) tre_path = TRE_LIB;
    else if (rexists(TRE_LEGACY)) tre_path = TRE_LEGACY;
  }
  size_t extra = 12 + strlen(shim) + (keep_others && oldpre ? strlen(oldpre) + 1 : 0)
                 + (tre_path ? strlen(tre_path) + 1 : 0);
  char** r = prep_alloc(m, sizeof(char*) * (n + 3) + extra); if (!r) return NULL;
  size_t k = 0;
  for (size_t i = 0; i < n; i++) {
    if (!strncmp(envp[i], "LD_PRELOAD=", 11) || !strncmp(envp[i], "FHS_EXE=", 8) ||
        !strncmp(envp[i], TRE_MARKER, sizeof(TRE_MARKER)-1)) continue;
    if (drop_ldlp && !strncmp(envp[i], "LD_LIBRARY_PATH=", 16)) continue;
    r[k++] = envp[i];
  }
  char* v = (char*)(r + n + 3); char* start = stpcpy(v, "LD_PRELOAD=");
  char* w = stpcpy(start, shim);
  int have_tre = 0;
  if ((keep_others || to_glibc) && oldpre) for (const char* t = oldpre; *t;) {
    t += strspn(t, ": "); size_t len = strcspn(t, ": ");
    int fhs = preload_is(t, len, "libfhs-bionic.so") || preload_is(t, len, "libfhs-glibc.so");
    int tre = preload_is(t, len, "libtermux-exec-ld-preload.so") ||
              preload_is(t, len, "libtermux-exec-direct-ld-preload.so") ||
              preload_is(t, len, "libtermux-exec-linker-ld-preload.so") ||
              preload_is(t, len, "libtermux-exec.so");
    if (keep_others && len && !fhs && !(tre && have_tre)) {
      if (w != start) *w++ = ':';
      memcpy(w, t, len); w += len;
    }
    if (tre) have_tre = 1;
    t += len;
  }
  if (to_glibc && (have_tre || restore)) r[k++] = TRE_MARKER "1";
  if (tre_path && !have_tre) {
    if (w != start) *w++ = ':';
    w = stpcpy(w, tre_path);
  }
  if (w != start) { *w = 0; r[k++] = v; }
  r[k] = NULL; return r;
}

static int envexact(char* const* e, const char* kv) {
  if (e) for (; *e; e++) if (!strcmp(*e, kv)) return 1;
  return 0;
}
static int envhas(char* const* e, const char* k) { if (e) for (; *e; e++) if (!strncmp(*e, k, strlen(k))) return 1; return 0; }

// ---- shared ELF classification cache (mmap'd file, shared between all processes, validated by file fingerprint) ----
#include <sys/mman.h>
#include <stdint.h>
enum { K_NONE = 0, K_STD = 2, K_CUSTOM = 3, K_BIONIC = 4, K_STATIC = 5 };
struct fslot { volatile uint32_t seq; uint32_t kind; uint64_t dev, ino, size; int64_t ms; uint32_t mns, pad; };
#define FSLOTS 4096
static struct fslot* fcache; static int fc_state;   // 0 = not initialised, 1 = ready, -1 = disabled
static long fc_hits, fc_miss; static int fc_dbg;
static void fc_init(void) {
  fc_state = -1; if (getenv("FHS_NOCACHE")) return; fc_dbg = getenv("FHS_DEBUG") != 0;
  int fd = syscall(SYS_openat, AT_FDCWD, PFX "/tmp/fhs-elf.v1.cache", O_RDWR | O_CREAT | O_CLOEXEC, 0600); if (fd < 0) return;
  if (syscall(SYS_ftruncate, fd, (long)(FSLOTS * sizeof(struct fslot)))) { close(fd); return; }
  void* m = mmap(0, FSLOTS * sizeof(struct fslot), PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0); close(fd);
  if (m == MAP_FAILED) return; fcache = m; fc_state = 1;
}
static unsigned fc_idx(const struct stat* st) { uint64_t h = st->st_ino * 0x9E3779B97F4A7C15ull ^ (uint64_t)st->st_dev * 0xC2B2AE3D27D4EB4Full; return (unsigned)(h >> 40) % FSLOTS; }
static int fc_get(const struct stat* st) {
  if (!fc_state) fc_init(); if (fc_state < 0) return 0;
  unsigned i = fc_idx(st);
  for (int p = 0; p < 4; p++) { struct fslot* s = &fcache[(i + p) % FSLOTS];
    uint32_t a = __atomic_load_n(&s->seq, __ATOMIC_ACQUIRE); if (a & 1) continue;
    uint32_t kind = s->kind; uint64_t dev = s->dev, ino = s->ino, size = s->size; int64_t ms = s->ms; uint32_t mns = s->mns;
    __atomic_thread_fence(__ATOMIC_ACQUIRE); if (a != __atomic_load_n(&s->seq, __ATOMIC_RELAXED)) continue;
    if (kind && dev == (uint64_t)st->st_dev && ino == (uint64_t)st->st_ino && size == (uint64_t)st->st_size && ms == st->st_mtim.tv_sec && mns == (uint32_t)st->st_mtim.tv_nsec) { fc_hits++; return kind; } }
  fc_miss++; return 0;
}
static void fc_put(const struct stat* st, int kind) {
  if (fc_state <= 0) return; unsigned i = fc_idx(st); struct fslot* t = 0;
  for (int p = 0; p < 4; p++) { struct fslot* s = &fcache[(i + p) % FSLOTS];
    if (!s->kind || (s->ino == (uint64_t)st->st_ino && s->dev == (uint64_t)st->st_dev)) { t = s; break; } }
  if (!t) t = &fcache[i];
  uint32_t a = __atomic_load_n(&t->seq, __ATOMIC_RELAXED); if (a & 1) return;
  if (!__atomic_compare_exchange_n(&t->seq, &a, a + 1, 0, __ATOMIC_ACQUIRE, __ATOMIC_RELAXED)) return;
  t->kind = kind; t->dev = st->st_dev; t->ino = st->st_ino; t->size = st->st_size; t->ms = st->st_mtim.tv_sec; t->mns = st->st_mtim.tv_nsec;
  __atomic_store_n(&t->seq, a + 2, __ATOMIC_RELEASE);
}
// A binary started as "ld.so --library-path ... binary" has the loader as /proc/self/exe, but programs like Chromium locate their data (and re-exec
// themselves) through it. FHS_EXE=<real binary> is put into the environment of such processes (and removed for all others); the glibc shim answers
// readlink("/proc/self/exe") with it and execve("/proc/self/exe") is redirected to it.
static char** envexe(struct prep_mem* m, char** e, const char* real) {
  if (!e) return NULL;
  size_t n = 0; while (e[n]) n++;
  char** r = prep_alloc(m, sizeof(char*) * (n + 3) + (real ? strlen(real) + 9 : 0));
  if (!r) return NULL;
  size_t k = 0;
  for (size_t i = 0; i < n; i++) if (strncmp(e[i], "FHS_EXE=", 8) && strncmp(e[i], "FHS_ARCH=", 9)) r[k++] = e[i];
  if (real) { char* v = (char*)(r + n + 3); stpcpy(stpcpy(v, "FHS_EXE="), real); r[k++] = v; }
  r[k++] = "FHS_ARCH=1";
  r[k] = NULL; return r;
}
// Arch programs may name private library folders in DT_RUNPATH (perl:
// /usr/lib/perl5/.../CORE). The loader opens those itself, past our path
// mapping, so hand it the same folders inside the Arch root. Returns the
// --library-path value, or the default one when there is nothing to add.
static char* arch_libpath(struct prep_mem* mem, const char* file) {
  static const char base[] = ARCH_RUNTIME ":" ARCH_ROOT "/usr/lib";
  char* out = (char*)base;
  int fd = FHS_SYS5(SYS_openat, AT_FDCWD, file, O_RDONLY | O_CLOEXEC, 0, 0);
  if (fd < 0) return out;
  Elf64_Ehdr eh; Elf64_Phdr ph[32]; Elf64_Dyn dyn; char list[512];
  unsigned long long dynoff = 0, dynsize = 0, strtab = 0, rpath = 0, runpath = 0, str = 0;
  int count = 0;
  if (pread(fd, &eh, sizeof eh, 0) == sizeof eh && eh.e_phentsize == sizeof *ph && eh.e_phnum <= 32 &&
      pread(fd, ph, eh.e_phnum * sizeof *ph, eh.e_phoff) == (ssize_t)(eh.e_phnum * sizeof *ph)) count = eh.e_phnum;
  for (int i = 0; i < count; i++) if (ph[i].p_type == PT_DYNAMIC) { dynoff = ph[i].p_offset; dynsize = ph[i].p_filesz; }
  for (unsigned long long at = 0; at + sizeof dyn <= dynsize; at += sizeof dyn) {
    if (pread(fd, &dyn, sizeof dyn, dynoff + at) != sizeof dyn || dyn.d_tag == DT_NULL) break;
    if (dyn.d_tag == DT_STRTAB) strtab = dyn.d_un.d_ptr;
    if (dyn.d_tag == DT_RPATH) rpath = dyn.d_un.d_val;
    if (dyn.d_tag == DT_RUNPATH) runpath = dyn.d_un.d_val;
  }
  if (!runpath) runpath = rpath;
  for (int i = 0; i < count; i++)
    if (ph[i].p_type == PT_LOAD && strtab >= ph[i].p_vaddr && strtab - ph[i].p_vaddr < ph[i].p_filesz)
      str = strtab - ph[i].p_vaddr + ph[i].p_offset;
  ssize_t n = runpath && str ? pread(fd, list, sizeof list - 1, str + runpath) : 0;
  close(fd);
  if (n <= 0) return out;
  list[n] = 0;
  size_t parts = 1; for (const char* c = list; *c; c++) parts += *c == ':';
  char* joined = prep_alloc(mem, sizeof base + strlen(list) + parts * sizeof ARCH_ROOT);
  if (!joined) return out;
  char* end = stpcpy(joined, base);
  for (char* dir = list; dir;) {
    char* next = strchr(dir, ':'); if (next) *next++ = 0;
    if (!strncmp(dir, "/usr/", 5) || !strncmp(dir, "/lib/", 5)) end = stpcpy(stpcpy(stpcpy(end, ":"), ARCH_ROOT), dir);
    dir = next;
  }
  return joined;
}

// returns 0 ok (outputs filled) or -1/errno
static int prepare(struct prep_mem* mem, const char* path, char* const argv[], char* const envp[], const char** op, char*** oa, char*** oe) {
  mem->chain = 0;
  if (envexact(envp, "FHS_OFF=1")) {
    *op = path; *oa = (char**)argv;
    int system = pre(path, "/system") || pre(path, "/apex") || pre(path, "/vendor");
    mem->chain = !system;
    *oe = envcopy(mem, envp, "", system, !system);
    return *oe ? 0 : -1;
  }
  // Bionic posix_spawn may call our execve again with the prepared loader.
  // Its static ELF header must not switch LD_PRELOAD back to the Bionic shim.
  if (path && !strcmp(path, LDSO) && envexact(envp, "LD_PRELOAD=" SHIM_G)) {
    *op = path; *oa = (char**)argv; *oe = (char**)envp; return 0;
  }
  char* buf = mem->path;
  char** av = (char**)argv; int depth = 0;
  { const char* fe = path && !strcmp(path, "/proc/self/exe") ? getenv("FHS_EXE") : 0; if (fe && fe[0]) path = fe; }
  for (;;) {
    const char* real = fmap(path, buf);
    struct stat st; int haveSt = FHS_SYS5(SYS_newfstatat, AT_FDCWD, real, &st, 0, 0) == 0;
    // Do not block reading FIFOs or turn directories into interpreter arguments.
    if (haveSt && !S_ISREG(st.st_mode)) { errno = EACCES; return -1; }
    int kind = haveSt ? fc_get(&st) : 0;
    if (kind) goto act;
    int fd = FHS_SYS5(SYS_openat, AT_FDCWD, real, O_RDONLY | O_CLOEXEC, 0, 0);
    unsigned char h[4096]; ssize_t n = 0;
    if (fd >= 0) { n = read(fd, h, sizeof h); close(fd); }
    if (fd < 0 || n < 4) { *op = real; *oa = av; *oe = (char**)envp; return 0; }
    if (h[0] == '#' && h[1] == '!') {
      if (depth++ >= 4) { errno = ELOOP; return -1; }
      // Passing a script as data to its interpreter would skip the kernel's X_OK check.
      if (FHS_SYS5(SYS_faccessat, AT_FDCWD, real, X_OK, 0, 0)) return -1;
      char line[512]; size_t m = n < 511 ? n : 511; memcpy(line, h, m); line[m] = 0; char* nl = strchr(line, '\n'); if (nl) *nl = 0;
      size_t end = strlen(line);
      while (end > 2 && strchr(" \t\r", line[end-1])) line[--end] = 0;
      if (end == 2) { errno = ENOEXEC; return -1; }
      char* ip = line + 2; while (*ip == ' ' || *ip == '\t') ip++;
      char* sp = ip; while (*sp && *sp != ' ' && *sp != '\t') sp++;
      char* arg = 0; if (*sp) { *sp++ = 0; while (*sp == ' ' || *sp == '\t') sp++; if (*sp) arg = sp; }
      int ac = 0; while (av[ac]) ac++;
      char** nv = prep_alloc(mem, sizeof(char*) * (ac + 4)); if (!nv) return -1; int k = 0;
      nv[k] = prep_dup(mem, ip); if (!nv[k++]) return -1;
      if (arg) { nv[k] = prep_dup(mem, arg); if (!nv[k++]) return -1; }
      nv[k] = prep_dup(mem, real); if (!nv[k++]) return -1;
      for (int i = 1; i < ac; i++) nv[k++] = av[i]; nv[k] = 0;
      av = nv; path = nv[0];
      continue;
    }
    if (n > 64 && !memcmp(h, ELFMAG, 4) && h[EI_CLASS] == ELFCLASS64) {
      Elf64_Ehdr* eh = (Elf64_Ehdr*)h; const char* interp = 0; char ibuf[256];
      for (int i = 0; i < eh->e_phnum; i++) { size_t off = eh->e_phoff + (size_t)i * eh->e_phentsize;
        if (off + sizeof(Elf64_Phdr) > (size_t)n) break; Elf64_Phdr* ph = (Elf64_Phdr*)(h + off);
        if (ph->p_type == PT_INTERP) {
          if (ph->p_offset + ph->p_filesz <= (size_t)n) interp = (const char*)h + ph->p_offset;
          else { int f2 = FHS_SYS5(SYS_openat, AT_FDCWD, real, O_RDONLY | O_CLOEXEC, 0, 0);
                 if (f2 >= 0) { ssize_t k = pread(f2, ibuf, sizeof ibuf - 1, ph->p_offset); close(f2); if (k > 0) { ibuf[k] = 0; interp = ibuf; } } }
          break; } }
      kind = !interp ? K_STATIC : strstr(interp, "ld-linux") ? ((!strncmp(interp, "/lib/", 5) || !strncmp(interp, "/lib64/", 7)) ? K_STD : K_CUSTOM) : K_BIONIC;
      if (haveSt) fc_put(&st, kind);
    } else { *op = real; *oa = av; *oe = (char**)envp; return 0; }
  act: {
      int ac = 0; while (av[ac]) ac++;
      if (kind == K_STD || kind == K_CUSTOM) {
        // Both standard and prefix-specific Linux interpreters use the same
        // Android copies of the matching Arch loader and libc.
        if (FHS_SYS5(SYS_faccessat, AT_FDCWD, real, X_OK, 0, 0)) return -1;
        char** nv = prep_alloc(mem, sizeof(char*) * (ac + 8)); if (!nv) return -1; int k = 0;
        nv[k++] = LDSO; nv[k++] = "--inhibit-cache";
        nv[k++] = "--library-path"; nv[k++] = arch_libpath(mem, real);
        nv[k++] = "--argv0"; nv[k++] = ac ? av[0] : (char*)real;
        nv[k++] = (char*)real;
        for (int i = 1; i < ac; i++) nv[k++] = av[i];
        nv[k] = 0;
        *op = LDSO; *oa = nv;
        *oe = envexe(mem, envcopy(mem, envp, SHIM_G, !envexact(envp, "FHS_KEEP_LDLP=1"), 0), real);
        return *oe ? 0 : -1;
      }
      if (kind == K_STATIC && !envhas(envp, "FHS_SUP=") && !envhas(envp, "FHS_STATIC=0") && rexists(FHS_DIR "/fhs-run")) {
        char** nv = prep_alloc(mem, sizeof(char*) * (ac + 3)); if (!nv) return -1; int k = 0;
        nv[k++] = FHS_DIR "/fhs-run"; nv[k++] = (char*)real; for (int i = 1; i < ac; i++) nv[k++] = av[i]; nv[k] = 0;
        *op = FHS_DIR "/fhs-run"; *oa = nv; *oe = (char**)envp; return 0;
      }
      // bionic (or unsupervised static) target: make sure no glibc shim is inherited
      // Also do NOT inject libfhs into Android /system or /apex binaries
      if (!strncmp(real, "/system/", 8) || !strncmp(real, "/apex/", 6) || !strncmp(real, "/vendor/", 8)) {
        *op = real; *oa = av; *oe = envcopy(mem, envp, "", 1, 0); return *oe ? 0 : -1;
      }
      mem->chain = kind == K_BIONIC;
      const char* shim = envexact(envp, "LD_PRELOAD=") ? "" : SHIM_B;
      *op = real; *oa = av; *oe = envcopy(mem, envp, shim, 0, 1); return *oe ? 0 : -1;
    }
  }
}

int execve(const char* path, char* const argv[], char* const envp[]) {
  struct prep_mem mem; mem.count = 0; const char* p; char **a, **e;
  int r = prepare(&mem, path, argv, envp, &p, &a, &e);
  if (!r) r = mem.chain && next_execve ? next_execve(p, a, e) : syscall(SYS_execve, p, a, e);
  prep_free(&mem); return r;
}
int execv(const char* path, char* const argv[]) { return execve(path, argv, environ); }
// Both PATH variants must look up virtual directories through the same mapping.
// Empty PATH components mean the working directory.
static int search_path(pid_t* pid, const char* file, const posix_spawn_file_actions_t* fa,
                       const posix_spawnattr_t* at, char* const argv[], char* const envp[], int spawn) {
  if (strchr(file, '/')) return spawn ? posix_spawn(pid, file, fa, at, argv, envp) : execve(file, argv, envp);
  const char* dir = getenv("PATH"); if (!dir) dir = "/usr/bin:/bin";
  int error = ENOENT;
  while (*file) {
    size_t len = strcspn(dir, ":");
    char candidate[PATH_MAX];
    if (len + 1 + strlen(file) < sizeof candidate) {
      if (len) { memcpy(candidate, dir, len); candidate[len] = '/'; }
      strcpy(candidate + (len ? len + 1 : 0), file);
      int rc;
      if (spawn) {
        char mapped[PATH_MAX];
        const char* target = envexact(envp, "FHS_OFF=1") ? candidate : fmap(candidate, mapped);
        if (FHS_SYS5(SYS_faccessat, AT_FDCWD, target, X_OK, 0, 0)) rc = errno;
        else rc = posix_spawn(pid, candidate, fa, at, argv, envp);
        if (!rc) return 0;
      } else {
        execve(candidate, argv, envp); rc = errno;
      }
      if (rc == EACCES) error = rc;
      else if (rc != ENOENT && rc != ENOTDIR) { error = rc; break; }
    }
    if (!dir[len]) break;
    dir += len + 1;
  }
  if (spawn) return error;
  errno = error; return -1;
}
int execvpe(const char* file, char* const argv[], char* const envp[]) {
  return search_path(NULL, file, NULL, NULL, argv, envp, 0);
}
int execvp(const char* file, char* const argv[]) { return execvpe(file, argv, environ); }
static int exec_args(const char* path, const char* arg, va_list ap, int search, int with_env) {
  va_list count; va_copy(count, ap);
  size_t n = 0;
  if (arg) { n = 1; while (va_arg(count, const char*)) n++; }
  va_end(count);
  char** av = malloc((n + 1) * sizeof(char*)); if (!av) return -1;
  if (arg) {
    av[0] = (char*)arg;
    for (size_t i = 1; i <= n; i++) av[i] = va_arg(ap, char*);
  } else av[0] = NULL;
  char* const* env = with_env ? va_arg(ap, char* const*) : environ;
  int rc = search ? execvpe(path, av, env) : execve(path, av, env);
  int saved = errno; free(av); errno = saved; return rc;
}
int execl(const char* path, const char* arg, ...) {
  va_list ap; va_start(ap, arg); int rc = exec_args(path, arg, ap, 0, 0); va_end(ap); return rc;
}
int execle(const char* path, const char* arg, ...) {
  va_list ap; va_start(ap, arg); int rc = exec_args(path, arg, ap, 0, 1); va_end(ap); return rc;
}
int execlp(const char* path, const char* arg, ...) {
  va_list ap; va_start(ap, arg); int rc = exec_args(path, arg, ap, 1, 0); va_end(ap); return rc;
}

static int (*real_spawn)(pid_t*, const char*, const posix_spawn_file_actions_t*, const posix_spawnattr_t*, char* const[], char* const[]);
int posix_spawn(pid_t* pid, const char* path, const posix_spawn_file_actions_t* fa, const posix_spawnattr_t* at, char* const argv[], char* const envp[]) {
  if (!real_spawn) real_spawn = dlsym(RTLD_NEXT, "posix_spawn");
  struct prep_mem mem; mem.count = 0; const char* p; char **a, **e;
  int r = prepare(&mem, path, argv, envp, &p, &a, &e);
  r = r ? errno : real_spawn(pid, p, fa, at, a, e);
  prep_free(&mem); return r;
}
int posix_spawnp(pid_t* pid, const char* file, const posix_spawn_file_actions_t* fa, const posix_spawnattr_t* at, char* const argv[], char* const envp[]) {
  return search_path(pid, file, fa, at, argv, envp, 1);
}
int system(const char* cmd) {
  if (!cmd) return 1; pid_t pid; char* av[] = {"sh", "-c", (char*)cmd, 0};
  int r = posix_spawn(&pid, "/bin/sh", 0, 0, av, environ); if (r) { errno = r; return -1; }
  int st; while (waitpid(pid, &st, 0) < 0) { if (errno != EINTR) return -1; }
  return st;
}

#ifdef GLIBC_BUILD
#include <stddef.h>
#include <sys/ioctl.h>
#include <termios.h>

// Android permits the original tty ioctls on app PTYs but can deny the
// termios2 requests used by Arch glibc. Without tty mode changes Readline
// receives an entire echoed line only after Enter. Linux arm64's old termios
// is the first 36 bytes of glibc's struct (19 control characters, no speeds).
_Static_assert(offsetof(struct termios, c_cc) == 17 && NCCS >= 19, "unexpected termios ABI");

int isatty(int fd) {
  struct termios t;
  return ioctl(fd, TCGETS, &t) == 0;
}

int tcgetattr(int fd, struct termios *t) {
  static int (*real)(int, struct termios *);
  if (!real) real = dlsym(RTLD_NEXT, "tcgetattr");
  int saved = errno;
  int rc = real(fd, t);
  if (rc == 0 || (errno != EACCES && errno != EPERM)) return rc;
  struct termios tmp = {0};
  if (ioctl(fd, TCGETS, &tmp) < 0) return -1;
  tmp.c_ospeed = tmp.c_cflag & CBAUD;
  tmp.c_ispeed = (tmp.c_cflag & CIBAUD) >> 16;
  if (!tmp.c_ispeed) tmp.c_ispeed = tmp.c_ospeed;
  *t = tmp;
  errno = saved;
  return 0;
}

int tcsetattr(int fd, int action, const struct termios *t) {
  static int (*real)(int, int, const struct termios *);
  if (!real) real = dlsym(RTLD_NEXT, "tcsetattr");
  int saved = errno;
  int rc = real(fd, action, t);
  if (rc == 0 || (errno != EACCES && errno != EPERM)) return rc;
  unsigned long request;
  switch (action) {
    case TCSANOW: request = TCSETS; break;
    case TCSADRAIN: request = TCSETSW; break;
    case TCSAFLUSH: request = TCSETSF; break;
    default: errno = EINVAL; return -1;
  }
  if (ioctl(fd, request, t) < 0) return -1;
  errno = saved;
  return 0;
}

// ------------------------------------------------------------------ path hooks (glibc world only)
#define REAL(ret, name, args) static ret (*r_##name) args; 
#define LOAD(name) if (!r_##name) r_##name = dlsym(RTLD_NEXT, #name)
#define P(x) char _b[PATH_MAX]; x = fmap(x, _b)
// Under fhs-run (ABI 1) the translated path goes to the kernel directly, tagged, instead of through libc and the supervisor,
// which would only pass it on. FHS_FAST_OFF=1 or no supervisor: libc as before.
#define FAST fhs_fast_active()
#define OMODE(fl, m) ((((fl) & O_CREAT) || ((fl) & O_TMPFILE) == O_TMPFILE) ? (m) : 0)

int open(const char* p, int fl, ...) { va_list ap; va_start(ap, fl); mode_t m = va_arg(ap, mode_t); va_end(ap);
  static int (*r)(const char*, int, ...); if (!r) r = dlsym(RTLD_NEXT, "open"); P(p);
  if (FAST) return FHS_TAGGED(SYS_openat, AT_FDCWD, p, fl, OMODE(fl, m), 0); return r(p, fl, m); }
int open64(const char* p, int fl, ...) { va_list ap; va_start(ap, fl); mode_t m = va_arg(ap, mode_t); va_end(ap);
  static int (*r)(const char*, int, ...); if (!r) r = dlsym(RTLD_NEXT, "open64"); P(p);
  if (FAST) return FHS_TAGGED(SYS_openat, AT_FDCWD, p, fl, OMODE(fl, m), 0); return r(p, fl, m); }
int openat(int d, const char* p, int fl, ...) { va_list ap; va_start(ap, fl); mode_t m = va_arg(ap, mode_t); va_end(ap);
  static int (*r)(int, const char*, int, ...); if (!r) r = dlsym(RTLD_NEXT, "openat"); P(p);
  if (FAST) return FHS_TAGGED(SYS_openat, d, p, fl, OMODE(fl, m), 0); return r(d, p, fl, m); }
int openat64(int d, const char* p, int fl, ...) { va_list ap; va_start(ap, fl); mode_t m = va_arg(ap, mode_t); va_end(ap);
  static int (*r)(int, const char*, int, ...); if (!r) r = dlsym(RTLD_NEXT, "openat64"); P(p);
  if (FAST) return FHS_TAGGED(SYS_openat, d, p, fl, OMODE(fl, m), 0); return r(d, p, fl, m); }
FILE* fopen(const char* p, const char* m) { static FILE* (*r)(const char*, const char*); if (!r) r = dlsym(RTLD_NEXT, "fopen"); P(p); return r(p, m); }
FILE* fopen64(const char* p, const char* m) { static FILE* (*r)(const char*, const char*); if (!r) r = dlsym(RTLD_NEXT, "fopen64"); P(p); return r(p, m); }
int stat(const char* p, struct stat* s) { static int (*r)(const char*, struct stat*); if (!r) r = dlsym(RTLD_NEXT, "stat"); P(p); if (FAST) return FHS_TAGGED(SYS_newfstatat, AT_FDCWD, p, s, 0, 0); return r(p, s); }
int lstat(const char* p, struct stat* s) { static int (*r)(const char*, struct stat*); if (!r) r = dlsym(RTLD_NEXT, "lstat"); P(p); if (FAST) return FHS_TAGGED(SYS_newfstatat, AT_FDCWD, p, s, AT_SYMLINK_NOFOLLOW, 0); return r(p, s); }
int stat64(const char* p, struct stat64* s) { static int (*r)(const char*, struct stat64*); if (!r) r = dlsym(RTLD_NEXT, "stat64"); P(p); if (FAST) return FHS_TAGGED(SYS_newfstatat, AT_FDCWD, p, s, 0, 0); return r(p, s); }
int lstat64(const char* p, struct stat64* s) { static int (*r)(const char*, struct stat64*); if (!r) r = dlsym(RTLD_NEXT, "lstat64"); P(p); if (FAST) return FHS_TAGGED(SYS_newfstatat, AT_FDCWD, p, s, AT_SYMLINK_NOFOLLOW, 0); return r(p, s); }
int fstatat(int d, const char* p, struct stat* s, int f) { static int (*r)(int, const char*, struct stat*, int); if (!r) r = dlsym(RTLD_NEXT, "fstatat"); P(p); if (FAST) return FHS_TAGGED(SYS_newfstatat, d, p, s, f, 0); return r(d, p, s, f); }
int fstatat64(int d, const char* p, struct stat64* s, int f) { static int (*r)(int, const char*, struct stat64*, int); if (!r) r = dlsym(RTLD_NEXT, "fstatat64"); P(p); if (FAST) return FHS_TAGGED(SYS_newfstatat, d, p, s, f, 0); return r(d, p, s, f); }
int statx(int d, const char* p, int f, unsigned m, struct statx* s) { static int (*r)(int, const char*, int, unsigned, struct statx*); if (!r) r = dlsym(RTLD_NEXT, "statx"); P(p); if (FAST) return FHS_TAGGED(SYS_statx, d, p, f, m, s); return r(d, p, f, m, s); }
int access(const char* p, int m) { static int (*r)(const char*, int); if (!r) r = dlsym(RTLD_NEXT, "access"); P(p); if (FAST) return FHS_TAGGED(SYS_faccessat, AT_FDCWD, p, m, 0, 0); return r(p, m); }
int faccessat(int d, const char* p, int m, int f) { static int (*r)(int, const char*, int, int); if (!r) r = dlsym(RTLD_NEXT, "faccessat"); P(p); if (FAST && !f) return FHS_TAGGED(SYS_faccessat, d, p, m, 0, 0); return r(d, p, m, f); }
static ssize_t fhs_selfexe(const char* p, char* b, size_t n) {   // readlink("/proc/self/exe") for processes started through the loader
  if (!p || strcmp(p, "/proc/self/exe")) return -2;
  const char* fe = getenv("FHS_EXE"); if (!fe || !fe[0]) return -2;
  size_t l = strlen(fe); if (l > n) l = n; memcpy(b, fe, l); return (ssize_t)l;
}
ssize_t readlink(const char* p, char* b, size_t n) { static ssize_t (*r)(const char*, char*, size_t); if (!r) r = dlsym(RTLD_NEXT, "readlink"); ssize_t x = fhs_selfexe(p, b, n); if (x != -2) return x; P(p); if (FAST) return FHS_TAGGED(SYS_readlinkat, AT_FDCWD, p, b, n, 0); return r(p, b, n); }
ssize_t readlinkat(int d, const char* p, char* b, size_t n) { static ssize_t (*r)(int, const char*, char*, size_t); if (!r) r = dlsym(RTLD_NEXT, "readlinkat"); ssize_t x = fhs_selfexe(p, b, n); if (x != -2) return x; P(p); if (FAST) return FHS_TAGGED(SYS_readlinkat, d, p, b, n, 0); return r(d, p, b, n); }

// popen/pclose: glibc's internal spawn bypasses our hooks, so reimplement via posix_spawn
static struct { FILE* f; pid_t pid; } pops[256];
FILE* popen(const char* cmd, const char* mode) {
  int rd = (mode[0] == 'r'); int p[2]; if (pipe2(p, O_CLOEXEC)) return NULL;
  posix_spawn_file_actions_t fa; posix_spawn_file_actions_init(&fa);
  if (rd) posix_spawn_file_actions_adddup2(&fa, p[1], 1); else posix_spawn_file_actions_adddup2(&fa, p[0], 0);
  char* av[] = {"sh", "-c", (char*)cmd, 0}; pid_t pid;
  int r = posix_spawn(&pid, "/bin/sh", &fa, 0, av, environ); posix_spawn_file_actions_destroy(&fa);
  if (r) { close(p[0]); close(p[1]); errno = r; return NULL; }
  int mine = rd ? p[0] : p[1]; close(rd ? p[1] : p[0]);
  FILE* f = fdopen(mine, rd ? "r" : "w"); if (!f) { close(mine); return NULL; }
  for (int i = 0; i < 256; i++) if (!pops[i].f) { pops[i].f = f; pops[i].pid = pid; break; }
  return f;
}
int pclose(FILE* f) {
  pid_t pid = -1; for (int i = 0; i < 256; i++) if (pops[i].f == f) { pid = pops[i].pid; pops[i].f = 0; }
  fclose(f); if (pid < 0) return -1; int st; while (waitpid(pid, &st, 0) < 0 && errno == EINTR); return st;
}

// legacy glibc (<2.33) stat wrappers and _FORTIFY variants used by older binaries
int __xstat(int v, const char* p, struct stat* s) { P(p); return FHS_SYS5(SYS_newfstatat, AT_FDCWD, p, s, 0, 0); }
int __xstat64(int v, const char* p, struct stat64* s) { P(p); return FHS_SYS5(SYS_newfstatat, AT_FDCWD, p, s, 0, 0); }
int __lxstat(int v, const char* p, struct stat* s) { P(p); return FHS_SYS5(SYS_newfstatat, AT_FDCWD, p, s, AT_SYMLINK_NOFOLLOW, 0); }
int __lxstat64(int v, const char* p, struct stat64* s) { P(p); return FHS_SYS5(SYS_newfstatat, AT_FDCWD, p, s, AT_SYMLINK_NOFOLLOW, 0); }
int __fxstatat(int v, int d, const char* p, struct stat* s, int fl) { P(p); return FHS_SYS5(SYS_newfstatat, d, p, s, fl, 0); }
int __fxstatat64(int v, int d, const char* p, struct stat64* s, int fl) { P(p); return FHS_SYS5(SYS_newfstatat, d, p, s, fl, 0); }
int __open_2(const char* p, int fl) { return open(p, fl); }
int __open64_2(const char* p, int fl) { return open64(p, fl); }
int __openat_2(int d, const char* p, int fl) { return openat(d, p, fl); }
int __openat64_2(int d, const char* p, int fl) { return openat64(d, p, fl); }
ssize_t __readlink_chk(const char* p, char* b, size_t n, size_t bl) { return readlink(p, b, n); }
ssize_t __readlinkat_chk(int d, const char* p, char* b, size_t n, size_t bl) { return readlinkat(d, p, b, n); }
DIR* opendir(const char* p) { static DIR* (*r)(const char*); if (!r) r = dlsym(RTLD_NEXT, "opendir"); P(p); return r(p); }
int chdir(const char* p) { static int (*r)(const char*); if (!r) r = dlsym(RTLD_NEXT, "chdir"); P(p); return r(p); }
int mkdir(const char* p, mode_t m) { static int (*r)(const char*, mode_t); if (!r) r = dlsym(RTLD_NEXT, "mkdir"); P(p); if (FAST) return FHS_TAGGED(SYS_mkdirat, AT_FDCWD, p, m, 0, 0); return r(p, m); }
int unlink(const char* p) { static int (*r)(const char*); if (!r) r = dlsym(RTLD_NEXT, "unlink"); P(p); if (FAST) return FHS_TAGGED(SYS_unlinkat, AT_FDCWD, p, 0, 0, 0); return r(p); }
int rmdir(const char* p) { static int (*r)(const char*); if (!r) r = dlsym(RTLD_NEXT, "rmdir"); P(p); if (FAST) return FHS_TAGGED(SYS_unlinkat, AT_FDCWD, p, AT_REMOVEDIR, 0, 0); return r(p); }
void* dlopen(const char* p, int fl) { static void* (*r)(const char*, int); if (!r) r = dlsym(RTLD_NEXT, "dlopen"); if (!p) return r(p, fl); P(p); return r(p, fl); }

// ---- SIGSYS -> ENOSYS. Android's app seccomp filter answers syscalls it does not allow (openat2 = 437 for Electron/Node, maybe others) with
// SIGSYS, which kills the process; a glibc program expects ENOSYS and falls back (openat). The handler resumes after the blocked svc with x0 = -ENOSYS.
// Applications that install their own SIGSYS handler (Chromium's sandbox, Crashpad treats SIGSYS as a crash) would replace ours: sigaction/signal for SIGSYS
// are answered without installing anything. FHS_SIGSYS=0 turns all of this off, FHS_SIGSYS_LOG=1 prints "fhs: SIGSYS syscall N -> ENOSYS" to stderr.
#include <ucontext.h>
static int fhs_sigsys_on, fhs_sigsys_log;   // log flag is read once in the constructor: no getenv() inside a signal handler
static void fhs_sigsys_handler(int sig, siginfo_t* si, void* uc) {
  (void)sig; if (si->si_code != 1 /* SYS_SECCOMP */) return;   // kill(SIGSYS) from a process: nothing to emulate
  if (fhs_sigsys_log) { char m[64] = "fhs: SIGSYS syscall "; size_t n = strlen(m); char d[12]; int k = 0; unsigned v = (unsigned)si->si_syscall;
    do { d[k++] = '0' + v % 10; v /= 10; } while (v); while (k) m[n++] = d[--k]; memcpy(m + n, " -> ENOSYS\n", 11); n += 11; int e = errno; if (write(2, m, n) < 0) {} errno = e; }
  ((ucontext_t*)uc)->uc_mcontext.regs[0] = (unsigned long long)(long long)-ENOSYS;
}
__attribute__((constructor)) static void fhs_sigsys_init(void) {
  const char* off = getenv("FHS_SIGSYS"); if (off && !strcmp(off, "0")) return;
  fhs_sigsys_log = getenv("FHS_SIGSYS_LOG") != 0;
  static int (*real)(int, const struct sigaction*, struct sigaction*); if (!real) real = dlsym(RTLD_NEXT, "sigaction"); if (!real) return;
  struct sigaction sa; memset(&sa, 0, sizeof sa); sa.sa_sigaction = fhs_sigsys_handler; sa.sa_flags = SA_SIGINFO | SA_NODEFER; sigemptyset(&sa.sa_mask);
  if (real(SIGSYS, &sa, 0) == 0) fhs_sigsys_on = 1;
}
int sigaction(int sig, const struct sigaction* act, struct sigaction* old) {
  static int (*r)(int, const struct sigaction*, struct sigaction*); if (!r) r = dlsym(RTLD_NEXT, "sigaction");
  if (sig == SIGSYS && fhs_sigsys_on && act) { if (old) r(sig, 0, old); return 0; }   // keep our handler; report success to the program
  return r(sig, act, old); }
sighandler_t signal(int sig, sighandler_t h) {
  static sighandler_t (*r)(int, sighandler_t); if (!r) r = dlsym(RTLD_NEXT, "signal");
  if (sig == SIGSYS && fhs_sigsys_on) return SIG_DFL;
  return r(sig, h); }
#endif

#ifndef GLIBC_BUILD
// The supervisor cannot change another process's working directory.
int chdir(const char* p) {
  static int (*r)(const char*);
  if (!r) r = dlsym(RTLD_NEXT, "chdir");
  if (p && p[0] == '/' && fhs_arch_mode()) { char b[PATH_MAX]; const char* m = fmap(p, b); return r(m); }
  return r(p);
}
#endif

#ifndef GLIBC_BUILD
#include "fhs-bionic-io.h"
#endif
