// Замены закрытым файлам /proc. Печатает «done», если всё верно.
#define _GNU_SOURCE
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#define CHECK(x) do { if (!(x)) { printf("%d: %s, errno %d\n", __LINE__, #x, errno); return 1; } } while (0)

static unsigned long long total(const char *line) {
    unsigned long long user = 0, nice, system, idle = 0;
    sscanf(line, "cpu %llu %llu %llu %llu", &user, &nice, &system, &idle);
    return user + idle;
}

int main(void) {
    char text[256], again[256];
    FILE *f = fopen("/proc/stat", "r");
    CHECK(f && fgets(text, sizeof text, f) && !strncmp(text, "cpu ", 4));
    int cores = 0;
    char line[256], started = 0;
    while (fgets(line, sizeof line, f)) {
        cores += !strncmp(line, "cpu", 3);
        started |= !strncmp(line, "btime ", 6);
    }
    CHECK(cores == sysconf(_SC_NPROCESSORS_ONLN) && started);
    // top не закрывает файл, а перематывает его.
    usleep(300000);
    rewind(f);
    CHECK(fgets(again, sizeof again, f) && total(again) > total(text));
    fclose(f);

    int fd = open("/proc/uptime", O_RDONLY);
    CHECK(fd >= 0 && read(fd, text, 20) > 0);
    usleep(30000);
    CHECK(lseek(fd, 0, SEEK_SET) == 0 && read(fd, again, 20) > 0 && atof(again) > atof(text));
    close(fd);

    double load[3];
    CHECK((f = fopen("/proc/loadavg", "re")) && fscanf(f, "%lf %lf %lf", load, load + 1, load + 2) == 3);
    fclose(f);
    CHECK(getloadavg(load, 3) == 3 && load[0] >= 0);
    CHECK(access("/proc/stat", R_OK) == 0);

    fd = openat(AT_FDCWD, "/sys/devices", O_RDONLY | O_DIRECTORY | O_CLOEXEC);
    CHECK(fd >= 0);
    DIR *d = fdopendir(fd);
    CHECK(d);
    closedir(d);

    // Выдуманных чисел быть не должно, писать в замену нельзя.
    if (geteuid() != 0) {
        CHECK(open("/proc/stat", O_WRONLY) < 0);
        CHECK(access("/proc/stat", W_OK) < 0);
    }
    CHECK(open("/proc/no-such-file", O_RDONLY) < 0 && errno == ENOENT);
    puts("done");
    return 0;
}
