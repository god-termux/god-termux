// Start a child without a shell's own shebang/ENOEXEC fallback.
#include <errno.h>
#include <spawn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>
extern char **environ;

#ifdef __GLIBC__
#include <pthread.h>
#include <termios.h>
static void *thread_main(void *arg) { return arg; }
#endif

int main(int argc, char **argv) {
    if (argc < 2 || !strcmp(argv[1], "child")) {
#ifdef __GLIBC__
        if (getenv("CHECK_ARCH_TTY")) {
            struct termios before, editing, after;
            if (!isatty(STDIN_FILENO) || isatty(STDOUT_FILENO) ||
                tcgetattr(STDIN_FILENO, &before)) return 104;
            editing = before;
            editing.c_lflag &= ~(ICANON | ECHO);
            editing.c_cc[VMIN] = 1;
            editing.c_cc[VTIME] = 0;
            if (tcsetattr(STDIN_FILENO, TCSADRAIN, &editing) ||
                tcgetattr(STDIN_FILENO, &after) || (after.c_lflag & (ICANON | ECHO)) ||
                after.c_cc[VMIN] != 1 || after.c_cc[VTIME] != 0) return 105;
            if (tcsetattr(STDIN_FILENO, TCSANOW, &before) ||
                tcgetattr(STDIN_FILENO, &after) || after.c_lflag != before.c_lflag) return 106;
            puts("tty OK");
            return 0;
        }
        if (getenv("CHECK_ARCH_THREADS")) {
            // glibc can register thread state while SIGSYS is blocked.
            pid_t child = fork();
            if (child < 0) return errno;
            if (!child) _exit(0);
            int status;
            if (waitpid(child, &status, 0) != child || !WIFEXITED(status) || WEXITSTATUS(status)) return 102;
            pthread_t thread;
            void *value = NULL;
            if (pthread_create(&thread, NULL, thread_main, argv) ||
                pthread_join(thread, &value) || value != argv) return 103;
            puts("fork and pthread OK");
            return 0;
        }
        if (getenv("SHOW_ARCH_LIBC")) {
            FILE *maps = fopen("/proc/self/maps", "r");
            if (!maps) return errno;
            char line[4096];
            int libc = 0, loader = 0;
            while (fgets(line, sizeof line, maps)) {
                if (strstr(line, "/var/lib/garch/runtime/libc.so.6")) libc = 1;
                if (strstr(line, "/var/lib/garch/runtime/ld-linux-aarch64.so.1")) loader = 1;
            }
            fclose(maps);
            printf("%d|%d|%s\n", loader, libc, getenv("FHS_ARCH") ?: "");
            return 0;
        }
        const char *back = getenv("RETURN_TO");
        if (back) {
            char *av[] = {(char *)back, "child", NULL};
            execve(back, av, environ);
            return errno;
        }
#endif
        printf("%s|%s|%s\n", getenv("LD_PRELOAD") ?: "", getenv("FHS_EXE") ?: "",
               getenv("LD_LIBRARY_PATH") ?: "");
        return 0;
    }
    if (argc != 3) return 100;
    if (getenv("CHILD_LIBS")) setenv("LD_LIBRARY_PATH", getenv("CHILD_LIBS"), 1);
    char *args[] = {argv[2], "child", NULL};
    if (!strcmp(argv[1], "spawn") || !strcmp(argv[1], "spawnp")) {
        pid_t pid;
        int rc = (!strcmp(argv[1], "spawnp") ? posix_spawnp : posix_spawn)
                 (&pid, argv[2], NULL, NULL, args, environ);
        if (rc) return rc;
        int status;
        if (waitpid(pid, &status, 0) < 0 || !WIFEXITED(status)) return 101;
        return WEXITSTATUS(status);
    }
    if (!strcmp(argv[1], "execle"))
        execle(argv[2], argv[2], "child", (char *)NULL, environ);
    else if (!strcmp(argv[1], "execvp"))
        execvp(argv[2], args);
    else {
        if (!strcmp(argv[1], "clear")) setenv("LD_PRELOAD", "", 1);
        execve(argv[2], args, environ);
    }
    return errno;
}
