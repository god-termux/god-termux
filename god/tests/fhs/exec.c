// Start a child without a shell's own shebang/ENOEXEC fallback.
#include <errno.h>
#include <spawn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>
extern char **environ;

int main(int argc, char **argv) {
    if (argc < 2 || !strcmp(argv[1], "child")) {
#ifdef __GLIBC__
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
