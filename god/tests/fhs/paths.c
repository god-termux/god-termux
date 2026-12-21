#define _GNU_SOURCE
#include <stdlib.h>
#include <assert.h>
#include <stdio.h>
#include <sys/syscall.h>
#include <unistd.h>
#include <time.h>
static unsigned long formats, probes;
#define snprintf(...) (formats++, snprintf(__VA_ARGS__))
#define syscall(...) (probes++, syscall(__VA_ARGS__))
#include "fhsmap.h"
#undef snprintf
#undef syscall
int main(void) {
  static const char* fixed[] = {"relative", "", "/", "/proc/self/exe", "/system/bin/sh", "/data/a", "/unknown/a",
    "/usr/bin/sh", "/bin/sh", "/usr/lib/libc.so.6", "/lib64/libc.so.6", "/usr/share/mime", "/etc/passwd",
    "/tmp", "/var/lib/dpkg/status", "/opt/missing-fhs-test", "/usr/missing-fhs-test",
    "/usr/bin/aarch64-linux-gnu-c++", "/bin/aarch64-linux-gnu-c++", "/usr/sbin/aarch64-linux-gnu-c++", "/sbin/sh", "/usr/sbin/missing-fhs-test",
    "/usr/lib/GraphicsMagick-1.3.49", "/lib/GraphicsMagick-1.3.49", "/usr/lib64/GraphicsMagick-1.3.49", "/lib64/missing-fhs-test",
    "/usr/bin/X11", "/usr/lib/libc.so.6", "/lib/ld-linux-aarch64.so.1", "/etc/X11", "/usr/share/gcc-14.2.1",
    "/usr", "/usr/", "/lib", "/lib/", "/lib64", "/bin", "/bin/", "/sbin", "/var", "/opt", "/etc", "/usr/lib", "/usr/lib/", "/usr/bin/",
    "/usr/libexec", "/usr/libexec/missing-fhs-test", "/usr/local/bin/missing-fhs-test", "/usr/binx/sh", "/usr/lib64x", "/usr/libx/a",
    "/libx", "/binx/sh", "/sbinx", "/etcx", "/tmpx", "/varx", "/optx", "/usrx/bin/sh", "/tmp/missing-fhs-test",
    "/etc/missing-fhs-dir/file", "/etc/X11/missing-fhs-file", "/usr/bin/missing-fhs-file", "/usr/lib/missing-fhs-dir/file", NULL};
  // Lengths around the PATH_MAX truncation point of both prefixes, and the longest possible input.
  static char longs[40][PATH_MAX]; int nl = 0; char out[PATH_MAX];
  static const char* heads[] = {"/usr/", "/usr/bin/", "/usr/lib64/", "/lib/", "/etc/", "/tmp/"};
  static const int sizes[] = {505, 3990, 4020, 4040, 4060, 4095};
  for (int a = 0; a < 6; a++) for (int b = 0; b < 6; b++) {
    char* q = longs[nl++]; size_t hl = strlen(heads[a]); memcpy(q, heads[a], hl); memset(q + hl, 'x', sizes[b] - hl); q[sizes[b]] = 0; }
  const char* paths[128]; int np = 0;
  for (int i = 0; fixed[i]; i++) paths[np++] = fixed[i];
  for (int i = 0; i < nl; i++) paths[np++] = longs[i];
  for (int i = 0; i < np; i++) {
    const char* mapped = fmap(paths[i], out);
    printf("%s\t%s\n", paths[i], mapped);
  }
  char changing[128];
  for (int i = 0; i < 512; i++) {
    sprintf(changing, "/usr/share/fhs-test-%d", i);
    printf("%s\t%s\n", changing, fmap(changing, out));
  }
  assert(!formats && !probes);
}
