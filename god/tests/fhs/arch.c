#include <assert.h>
#include "fhsmap.h"

static void check(const char *path, const char *expected) {
    char out[PATH_MAX];
    assert(!strcmp(fmap(path, out), expected));
}

int main(int argc, char **argv) {
    assert(argc == 2);
    check("/system/bin/sh", "/system/bin/sh");
    check("/proc/self/exe", "/proc/self/exe");
    check("/usr2/bin", "/usr2/bin");
    check("/runner", "/runner");
    check("relative", "relative");
    if (!strcmp(argv[1], "host")) {
        assert(!fhs_arch_mode());
        check("/", "/");
        check("/run", "/run");
        return 0;
    }
    if (!strcmp(argv[1], "scriptlet")) {
        assert(!fhs_arch_mode());
        setenv("FHS_ARCH", "1", 1);
    }
    assert(fhs_arch_mode());
    check("/", ARCH_ROOT "/");
    check("/run", ARCH_ROOT "/run");
    check("/srv/test", ARCH_ROOT "/srv/test");
    check("/bin/sh", ARCH_ROOT "/bin/sh");
    check("/lib/ld-linux-aarch64.so.1", ARCH_ROOT "/lib/ld-linux-aarch64.so.1");
    check("/usr/bin/host-only", ARCH_ROOT "/usr/bin/host-only");
    check("/etc/os-release", ARCH_ROOT "/etc/os-release");
    fhs_create = 1;
    check("/tmp/new", ARCH_ROOT "/tmp/new");
    check("/var/lib/pacman", ARCH_ROOT "/var/lib/pacman");
    char huge[PATH_MAX];
    memset(huge, 'x', sizeof huge);
    memcpy(huge, "/usr/", 5);
    huge[sizeof huge - 1] = 0;
    check(huge, "");
}
