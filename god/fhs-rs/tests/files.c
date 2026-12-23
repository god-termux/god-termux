// Every call takes a guest path. Prints "name errno" for a failure and nothing for success.
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <ftw.h>
#include <glob.h>
#include <spawn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/inotify.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/statvfs.h>
#include <sys/time.h>
#include <sys/un.h>
#include <sys/vfs.h>
#include <sys/wait.h>
#include <sys/xattr.h>
#include <unistd.h>
#include <utime.h>
#include <dirent.h>
#include <libintl.h>

#define OK(name, test) do { errno = 0; if (!(test)) printf("%s %d\n", name, errno); } while (0)
extern char **environ;
static int seen;
static int visit(const char *p, const struct stat *s, int t, struct FTW *f) { seen++; return 0; }
static int put(const char *p) { int fd = open(p, O_CREAT | O_WRONLY | O_TRUNC, 0644); if (fd < 0) return -1; write(fd, "text", 4); return close(fd); }
static int sock(const char *path, int listen_too) {
  struct sockaddr_un a = {.sun_family = AF_UNIX};
  strcpy(a.sun_path, path);
  int s = socket(AF_UNIX, SOCK_STREAM, 0), c = socket(AF_UNIX, SOCK_STREAM, 0);
  int ok = !bind(s, (void *)&a, sizeof a) && !listen(s, 1) && !connect(c, (void *)&a, sizeof a);
  int e = errno; close(s); close(c); errno = e; return ok;
}

int main(void) {
  char b[4096], t[64]; struct stat st;
  int d = open("/usr/share", O_RDONLY | O_DIRECTORY);
  OK("put", !put("/usr/share/a"));
  OK("rename", !rename("/usr/share/a", "/usr/share/b") && !access("/usr/share/b", F_OK) && access("/usr/share/a", F_OK));
  OK("renameat", !renameat(AT_FDCWD, "/usr/share/b", d, "c"));
  OK("renameat2", !renameat2(AT_FDCWD, "/usr/share/c", AT_FDCWD, "/usr/share/a", 0));
  OK("symlink", !symlink("/usr/share/a", "/etc/abs") && !stat("/etc/abs", &st) && st.st_size == 4);
  OK("symlinkat", !symlinkat("../usr/share/a", AT_FDCWD, "/etc/rel") && !stat("/etc/rel", &st));
  OK("readlink", readlink("/etc/abs", b, sizeof b) == 12 && !memcmp(b, "/usr/share/a", 12));
  OK("readlink-short", readlink("/etc/abs", b, 4) == 4 && !memcmp(b, "/usr", 4));
  OK("readlinkat", readlinkat(AT_FDCWD, "/etc/rel", b, sizeof b) == 14 && !memcmp(b, "../usr/share/a", 14));
  OK("realpath", realpath("/etc/abs", b) && !strcmp(b, "/usr/share/a"));
  char *r = realpath("/etc/../etc/rel", NULL); OK("realpath-null", r && !strcmp(r, "/usr/share/a"));
  r = canonicalize_file_name("/etc/rel"); OK("canonicalize", r && !strcmp(r, "/usr/share/a"));
  OK("realpath-host", realpath("/proc/self", b) && !strncmp(b, "/proc/", 6));
  OK("realpath-none", !realpath("/etc/none", b) && errno == ENOENT);
  OK("chmod", !chmod("/usr/share/a", 0600) && !stat("/usr/share/a", &st) && (st.st_mode & 0777) == 0600);
  OK("fchmodat", !fchmodat(AT_FDCWD, "/usr/share/a", 0644, 0));
  OK("chown", !chown("/usr/share/a", -1, -1));
  OK("lchown", !lchown("/etc/abs", -1, -1));
  OK("fchownat", !fchownat(AT_FDCWD, "/usr/share/a", -1, -1, 0));
  OK("eaccess", !eaccess("/usr/share", R_OK | X_OK));
  OK("euidaccess", !euidaccess("/usr/share/a", R_OK));
  OK("truncate", !truncate("/usr/share/a", 2) && !stat("/usr/share/a", &st) && st.st_size == 2);
  struct timespec ts[2] = {{1, 0}, {1, 0}}; struct timeval tv[2] = {{2, 0}, {2, 0}}; struct utimbuf ut = {3, 3};
  OK("utimensat", !utimensat(AT_FDCWD, "/usr/share/a", ts, 0) && !stat("/usr/share/a", &st) && st.st_mtime == 1);
  OK("utimes", !utimes("/usr/share/a", tv) && !lutimes("/etc/abs", tv));
  OK("utime", !utime("/usr/share/a", &ut) && !stat("/usr/share/a", &st) && st.st_mtime == 3);
  int f = open("/usr/share/a", O_RDONLY); OK("futimens", !futimens(f, ts)); close(f);
  struct statfs sf; struct statvfs sv;
  OK("statfs", !statfs("/usr/share", &sf) && !statvfs("/usr/share", &sv));
  OK("pathconf", pathconf("/usr/share", _PC_NAME_MAX) > 0);
  OK("mkdirat", !mkdirat(AT_FDCWD, "/usr/share/dir", 0755));
  OK("mkfifo", !mkfifo("/tmp/fifo", 0600) && !unlinkat(AT_FDCWD, "/tmp/fifo", 0));
  OK("remove", !put("/tmp/x") && !remove("/tmp/x") && !mkdir("/tmp/y", 0700) && !remove("/tmp/y"));
  OK("creat", (f = creat("/tmp/x", 0600)) >= 0 && !close(f) && !unlink("/tmp/x"));
  strcpy(t, "/tmp/one.XXXXXX"); f = mkstemp(t);
  OK("mkstemp", f >= 0 && !strncmp(t, "/tmp/one.", 9) && !strstr(t, "XXXXXX") && strlen(t) == 15 && !unlink(t)); close(f);
  strcpy(t, "/tmp/two.XXXXXX.txt"); f = mkostemps(t, 4, O_CLOEXEC);
  OK("mkostemps", f >= 0 && strlen(t) == 19 && !strcmp(t + 15, ".txt") && !unlink(t)); close(f);
  strcpy(t, "/tmp/dir.XXXXXX"); OK("mkdtemp", mkdtemp(t) == t && !strstr(t, "XXXXXX") && !rmdir(t));
  strcpy(t, "/none/dir.XXXXXX"); OK("mkdtemp-none", !mkdtemp(t) && errno == ENOENT);
  char rel[] = "rel.XXXXXX"; f = mkstemp(rel); OK("mkstemp-rel", f >= 0 && !unlink(rel)); close(f);
  FILE *tf = tmpfile(); OK("tmpfile", tf && fputs("hi", tf) >= 0 && !fseek(tf, 0, SEEK_SET) && fgetc(tf) == 'h' && !fclose(tf));
  FILE *fr = fopen("/usr/share/a", "r"); OK("freopen", (fr = freopen("/etc/rel", "r", fr)) && fgetc(fr) == 't');
  struct dirent **names; int n = scandir("/usr/share", &names, NULL, alphasort); OK("scandir", n == 4);
  OK("nftw", !nftw("/usr/share", visit, 8, FTW_PHYS) && seen == 3);
  glob_t g = {0}; g.gl_offs = 1;
  OK("glob", !glob("/etc/a*", GLOB_DOOFFS, NULL, &g) && !glob("/usr/share/*", GLOB_DOOFFS | GLOB_APPEND, NULL, &g) && g.gl_pathc == 3);
  if (g.gl_pathc == 3) OK("glob-names", !strcmp(g.gl_pathv[1], "/etc/abs") && !strcmp(g.gl_pathv[2], "/usr/share/a") && !strcmp(g.gl_pathv[3], "/usr/share/dir"));
  globfree(&g);
  f = inotify_init1(0); OK("inotify", inotify_add_watch(f, "/usr/share", IN_CREATE) >= 0);
  OK("getxattr", getxattr("/usr/share/a", "user.none", b, sizeof b) < 0 && errno != ENOENT);
  OK("bindtextdomain", bindtextdomain("x", "/usr/share/locale") != NULL);
  OK("socket", sock("/tmp/s", 1));
  // A path that is legal for the guest but too long once mapped.
  OK("socket-long", !mkdir("/tmp/long-directory-name-for-a-socket-0123456789", 0700)
    && sock("/tmp/long-directory-name-for-a-socket-0123456789/a-long-socket-name-0123456789-0123456789", 1));
  OK("socket-none", !sock("/none/s", 1) && errno == ENOENT);
  posix_spawn_file_actions_t fa; posix_spawn_file_actions_init(&fa);
  posix_spawn_file_actions_addopen(&fa, 1, "/tmp/out", O_CREAT | O_WRONLY, 0600);
  char *args[] = {"echo", "spawned", NULL}; pid_t pid; int status = 1;
  OK("spawn-open", !posix_spawn(&pid, "/system/bin/echo", &fa, NULL, args, environ) && waitpid(pid, &status, 0) == pid && !status && !stat("/tmp/out", &st) && st.st_size == 8);
  f = shm_open("/pool", O_RDWR | O_CREAT | O_EXCL, 0600); int again = shm_open("pool", O_RDWR, 0);
  OK("shm", f >= 0 && again >= 0 && write(f, "x", 1) == 1 && read(again, b, 1) == 1 && !shm_unlink("/pool") && shm_unlink("/pool") && errno == ENOENT);
  OK("shm-name", shm_open("/a/b", O_RDWR | O_CREAT, 0600) < 0 && errno == EINVAL);
  puts("done");
}
