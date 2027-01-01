// Every call takes a guest path. Prints "name errno" for a failure and nothing for success.
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <fts.h>
#include <netdb.h>
#include <arpa/inet.h>
#include <resolv.h>
#include <sys/shm.h>
#include <grp.h>
#include <ifaddrs.h>
#include <net/if.h>
#include <pty.h>
#include <pwd.h>
#include <signal.h>
#include <termios.h>
#include <ftw.h>
#include <glob.h>
#include <semaphore.h>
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
extern int early;
static int caught;
// With every signal masked, a call that Android forbids used to kill the program here.
static void on_signal(int s) { caught = !faccessat(AT_FDCWD, "/usr/share", R_OK, AT_EACCESS); }
static int run(const char *path, posix_spawn_file_actions_t *fa, posix_spawnattr_t *at) {
  char *args[] = {(char *)path, NULL}; pid_t p; int st = 0;
  int e = posix_spawn(&p, path, fa, at, args, environ); if (e) { errno = e; return -1; }
  return waitpid(p, &st, 0) == p ? st : -1;
}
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
  // Android has no hard links. Another folder: "copy it yourself". The same one is a lock, as in fontconfig.
  OK("link-far", link("/usr/share/a", "/etc/hard") ? errno == EXDEV : !unlink("/etc/hard"));
  OK("link-lock", link("/usr/share/a", "/usr/share/hard") ? errno == EPERM : !unlink("/usr/share/hard"));
  OK("linkat-lock", linkat(AT_FDCWD, "/usr/share/a", AT_FDCWD, "/usr/share/hard", 0) ? errno == EPERM : !unlink("/usr/share/hard"));
  OK("chmod", !chmod("/usr/share/a", 0600) && !stat("/usr/share/a", &st) && (st.st_mode & 0777) == 0600);
  OK("fchmodat", !fchmodat(AT_FDCWD, "/usr/share/a", 0644, 0));
  OK("chown", !chown("/usr/share/a", -1, -1));
  OK("lchown", !lchown("/etc/abs", -1, -1));
  OK("fchownat", !fchownat(AT_FDCWD, "/usr/share/a", -1, -1, 0));
  // Without root a file has one owner. Only package scripts are told that the change went well.
  OK("chown-other", chown("/usr/share/a", 0, 0) && errno == EPERM);
  setenv("FHS_HOOK", "1", 1);
  int held = open("/usr/share/a", O_RDONLY);
  OK("chown-hook", !chown("/usr/share/a", 0, 0) && !lchown("/etc/abs", 0, 0) && !fchown(held, 0, 0) && !fchownat(d, "a", 0, 0, 0));
  OK("chown-hook-none", chown("/usr/share/none", 0, 0) && errno == ENOENT);
  unsetenv("FHS_HOOK"); close(held);
  // A nameless file could only be named by a hard link.
  OK("tmpfile", open("/tmp", O_TMPFILE | O_RDWR, 0600) < 0 && errno == EOPNOTSUPP && openat(AT_FDCWD, "/tmp", O_TMPFILE | O_RDWR, 0600) < 0 && errno == EOPNOTSUPP);
  held = open("/tmp", O_TMPFILE | O_EXCL | O_RDWR, 0600); OK("tmpfile-excl", held >= 0); close(held);
  OK("audit", (held = socket(AF_NETLINK, SOCK_RAW, 9)) >= 0 || errno == EPROTONOSUPPORT); close(held);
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
  // A named semaphore is shared with a child that opens it by name.
  sem_t *sem = sem_open("/lock", O_CREAT | O_EXCL, 0600, 1); int value = -1;
  OK("sem", sem != SEM_FAILED && !sem_getvalue(sem, &value) && value == 1 && !sem_wait(sem) && sem_trywait(sem) && errno == EAGAIN);
  OK("sem-exists", sem_open("/lock", O_CREAT | O_EXCL, 0600, 1) == SEM_FAILED && errno == EEXIST);
  if (!(pid = fork())) { sem_t *other = sem_open("lock", O_CREAT, 0600, 9); _exit(other == SEM_FAILED || sem_post(other) || sem_close(other)); }
  OK("sem-child", waitpid(pid, &status, 0) == pid && !status && !sem_getvalue(sem, &value) && value == 1);
  OK("sem-unlink", !sem_close(sem) && !sem_unlink("/lock") && sem_unlink("/lock") && errno == ENOENT);
  OK("sem-none", sem_open("/lock", 0) == SEM_FAILED && errno == ENOENT);
  OK("sem-name", sem_open("/a/b", O_CREAT, 0600, 1) == SEM_FAILED && errno == EINVAL);
  OK("constructor", !early);
  OK("slashes", !stat("//usr/share/a", &st) && !stat("///etc/abs", &st));
  memset(b, 'a', sizeof b); memcpy(b, "/tmp/", 5); b[4090] = 0;
  OK("too-long", fstatat(d, b, &st, AT_EMPTY_PATH) == -1);
  char cwd[64]; char here[4096]; getcwd(here, sizeof here);
  OK("getcwd", !chdir("/usr/share") && getcwd(cwd, sizeof cwd) && !strcmp(cwd, "/usr/share"));
  OK("getcwd-short", getcwd(cwd, 11) && !getcwd(cwd, 10) && errno == ERANGE);
  char *own = getcwd(NULL, 0); OK("getcwd-null", own && !strcmp(own, "/usr/share"));
  OK("realpath-relative", realpath("a", b) && !strcmp(b, "/usr/share/a"));
  OK("realpath-root", realpath("/", b) && !strcmp(b, "/") && !chdir("/") && getcwd(cwd, 2) && !strcmp(cwd, "/"));
  OK("getcwd-host", !chdir(here) && getcwd(b, sizeof b) && !strcmp(b, here));
  OK("open-null", open(NULL, O_RDONLY | O_DIRECTORY) < 0 && errno == EFAULT);
  FILE *memory = fmemopen(b, 5, "r"); errno = 0; rewind(memory); OK("rewind", errno == 0);
  struct sigaction act = {.sa_handler = on_signal}; sigfillset(&act.sa_mask);
  OK("handler", !sigaction(SIGUSR1, &act, NULL) && !raise(SIGUSR1) && caught);
  int script = open("/usr/share/run.sh", O_CREAT | O_WRONLY, 0755); write(script, "#!/system/bin/sh\nexit 6\n", 24); close(script);
  posix_spawn_file_actions_t move; posix_spawn_file_actions_init(&move); posix_spawn_file_actions_addchdir_np(&move, "/usr/share");
  OK("spawn-chdir", run("./run.sh", &move, NULL) == 6 << 8);
  posix_spawnattr_t at; posix_spawnattr_init(&at); posix_spawnattr_setflags(&at, POSIX_SPAWN_RESETIDS);
  OK("spawn-ids", run("/usr/share/run.sh", NULL, &at) == 6 << 8);
  if (!(pid = fork())) { char *av[] = {"run.sh", NULL}; fexecve(open("/usr/share/run.sh", O_RDONLY), av, environ); _exit(1); }
  OK("fexecve", waitpid(pid, &status, 0) == pid && status == 6 << 8);
  OK("static", run("/srv/static", NULL, NULL) == 0);
  uid_t u = getuid(); gid_t gid = getgid();
  OK("own-ids", !setuid(u) && !setgid(gid) && !setreuid(-1, u) && !setresgid(gid, -1, gid) && !setegid(gid));
  OK("other-ids", setuid(u + 1) && errno == EPERM && setgid(0) && errno == EPERM && setgroups(0, NULL) && errno == EPERM);
  struct passwd *pw = getpwnam("guest"); OK("passwd-name", pw && pw->pw_uid == 1234 && !strcmp(pw->pw_dir, "/srv"));
  pw = getpwuid(0); OK("passwd-id", pw && !strcmp(pw->pw_name, "root"));
  setenv("USER", "me", 1); pw = getpwnam("me"); OK("passwd-own-name", pw && pw->pw_uid == u && !strcmp(pw->pw_dir, getenv("HOME")));
  OK("passwd-none", !getpwnam("nobody-here"));
  // glibc of Termux makes up users of Android itself, glibc of Arch does not.
  if (getenv("ARCH_LIBC")) {
    OK("passwd-no-id", !getpwuid(4242));
    pw = getpwuid(u); OK("passwd-own", pw && !strcmp(pw->pw_name, "me") && pw->pw_uid == u);
    struct passwd one, *found; OK("passwd-small", getpwuid_r(0, &one, b, 4, &found) == ERANGE && !found);
  }
  struct group *gr = getgrnam("people"); OK("group", gr && gr->gr_gid == 7 && !strcmp(gr->gr_mem[0], "guest") && !gr->gr_mem[2]);
  gr = getgrgid(gid); OK("group-own", gr && gr->gr_gid == gid);
  struct ifaddrs *list = NULL, *i; int local = 0;
  OK("interfaces", !getifaddrs(&list));
  for (i = list; i; i = i->ifa_next) local |= i->ifa_addr && i->ifa_addr->sa_family == AF_INET && !strcmp(i->ifa_name, "lo") && (i->ifa_flags & IFF_LOOPBACK);
  freeifaddrs(list); OK("loopback", local && if_nametoindex("lo") == 1 && if_indextoname(1, b) && !strcmp(b, "lo") && !if_nametoindex("none0"));
  struct if_nameindex *index = if_nameindex(); OK("if_nameindex", index && index[0].if_index); if_freenameindex(index);
  int m, s; struct termios tty; char name[64];
  OK("ttyname", !openpty(&m, &s, name, NULL, NULL) && ttyname(s) && !strcmp(ttyname(s), name) && ttyname_r(s, b, 4) == ERANGE && !ttyname(d));
  OK("speed", !tcgetattr(s, &tty) && cfgetospeed(&tty) == B38400 && !cfsetspeed(&tty, B115200) && !tcsetattr(s, TCSANOW, &tty)
    && !tcgetattr(s, &tty) && cfgetospeed(&tty) == B115200 && cfgetispeed(&tty) == B115200 && !tcdrain(s));
  struct shmid_ds ds; int id = shmget(77, 5000, IPC_CREAT | IPC_EXCL | 0600);
  OK("shmget", id >= 0 && shmget(77, 0, 0) == id && shmget(77, 9000, 0) == -1 && errno == EINVAL && shmget(78, 1, 0) == -1 && errno == ENOENT);
  char *shared = shmat(id, NULL, 0); OK("shmat", shared != (char *)-1 && !shared[4999]);
  if (!(pid = fork())) { char *same = shmat(id, NULL, 0); strcpy(same, "child"); raise(SIGKILL); }
  OK("shm-child", waitpid(pid, &status, 0) == pid && !strcmp(shared, "child"));
  OK("shm-stat", !shmctl(id, IPC_STAT, &ds) && ds.shm_nattch == 1 && ds.shm_segsz == 5000 && ds.shm_cpid == getpid());
  OK("shm-remove", !shmctl(id, IPC_RMID, NULL) && !shmctl(id, IPC_STAT, &ds) && shmget(77, 1, 0) == -1);
  OK("shmdt", !shmdt(shared) && shmdt(shared) == -1 && shmctl(id, IPC_STAT, &ds) == -1 && errno == EINVAL);
  mkdir("/srv/walk", 0755); mkdir("/srv/walk/in", 0755); put("/srv/walk/in/leaf");
  char *roots[] = {"/srv/walk", NULL}; FTS *walk = fts_open(roots, FTS_PHYSICAL | FTS_NOCHDIR, NULL); FTSENT *e; int right = 0;
  while (walk && (e = fts_read(walk))) right += strlen(e->fts_path) == e->fts_pathlen && !strncmp(e->fts_path, "/srv/walk", 9);
  OK("fts", walk && right == 5 && !fts_close(walk));
  put("/etc/hosts"); FILE *h = fopen("/etc/hosts", "w"); fputs("# note\n10.1.2.3 main.test other.test # tail\n::7 main.test", h); fclose(h);
  h = fopen("/etc/resolv.conf", "w"); fputs("nameserver 10.0.0.1\nnameserver 10.0.0.2\n", h); fclose(h);
  struct addrinfo want = {.ai_socktype = SOCK_STREAM, .ai_flags = AI_CANONNAME}, *ai = NULL;
  OK("hosts", !getaddrinfo("main.test", "80", &want, &ai) && ai->ai_next && !ai->ai_next->ai_next && !strcmp(ai->ai_canonname, "main.test")); freeaddrinfo(ai);
  struct hostent *he = gethostbyname("OTHER.test"), hr, *hp; int herr;
  OK("hosts-name", he && !strcmp(he->h_name, "main.test") && *(in_addr_t *)he->h_addr_list[0] == inet_addr("10.1.2.3"));
  OK("hosts-name-r", !gethostbyname_r("other.test", &hr, b, sizeof b, &hp, &herr) && hp && !strcmp(hr.h_name, "main.test") && gethostbyname_r("other.test", &hr, b, 8, &hp, &herr) == ERANGE);
  struct __res_state rs = {0};
  OK("resolver", !res_ninit(&rs) && rs.nscount == 2 && (!getenv("ARCH_LIBC") || rs.nsaddr_list[1].sin_addr.s_addr == inet_addr("10.0.0.2")) && !res_init() && _res.nscount == 2);
  puts("done");
}
