#pragma once
#include <elf.h>
#include <sys/mman.h>

// Android sends SIGSYS before any preload constructor can run. Report ENOSYS
// for optional thread registrations in ld.so, _Fork and pthread startup (where
// signals may be blocked). Only modify a private copy, leaving both
// package-owned ELFs untouched. Refuse unfamiliar or ambiguous instruction sites.
static int adapt_arch_elf(unsigned char *data, size_t size, int libc) {
  const Elf64_Ehdr *e = (const Elf64_Ehdr *)data;
  if (size < sizeof(*e) || memcmp(e->e_ident, ELFMAG, SELFMAG) ||
      e->e_ident[EI_CLASS] != ELFCLASS64 || e->e_ident[EI_DATA] != ELFDATA2LSB ||
      e->e_type != ET_DYN || e->e_machine != EM_AARCH64 ||
      e->e_phentsize != sizeof(Elf64_Phdr) || e->e_phoff % _Alignof(Elf64_Phdr) ||
      e->e_phoff > size || e->e_phnum > (size - e->e_phoff) / sizeof(Elf64_Phdr)) return -1;
  const Elf64_Phdr *ph = (const Elf64_Phdr *)(data + e->e_phoff);
  // Exact AArch64 sequences preceding svc #0. Only the ldrb offset in
  // ld.so depends on the placement of the loader's data segment.
  static const struct {
    int libc, count;
    uint32_t insn[7];
  } sites[] = {
    {0, 7, {0xd2800c68, 0xf9007681, 0x39400000, 0xd2800301, 0x39104680, 0xd1190260, 0xa90d8280}}, // robust
    {0, 3, {0xd2978003, 0xd28024a8, 0xf2ba8503}}, // rseq
    {1, 3, {0xd2800301, 0xd2800c68, 0xa90d80c0}}, // _Fork: robust
    {1, 4, {0xd2800301, 0xd2800c68, 0xf9400000, 0x91038000}}, // pthread: robust
    {1, 4, {0xf2ba8503, 0xd28024a8, 0xb9000480, 0xaa0403e0}}, // pthread: rseq
  };
  enum { NSITES = sizeof(sites) / sizeof(sites[0]) };
  uint32_t *found[NSITES] = {0};
  for (int i = 0; i < e->e_phnum; ++i) {
    if (ph[i].p_type != PT_LOAD || !(ph[i].p_flags & PF_X)) continue;
    size_t off = ph[i].p_offset, len = ph[i].p_filesz;
    if (off % 4 || off > size || len > size - off) return -1;
    uint32_t *words = (uint32_t *)(data + off);
    for (size_t j = 3; j < len / 4; ++j) {
      uint32_t *p = words + j;
      if (*p != 0xd4000001) continue; // svc #0
      for (int k = 0; k < NSITES; ++k) {
        int n = sites[k].count;
        if (sites[k].libc != libc || j < (size_t)n) continue;
        int m = 0;
        for (; m < n; ++m) {
          uint32_t word = p[m - n];
          if (k == 0 && m == 2) word &= 0xffc003ff;
          if (word != sites[k].insn[m]) break;
        }
        if (m != n) continue;
        if (found[k]) return -1;
        found[k] = p;
      }
    }
  }
  for (int k = 0; k < NSITES; ++k) {
    if (sites[k].libc != libc) continue;
    if (!found[k]) return -1;
    *found[k] = 0x928004a0; // mov x0,#-ENOSYS
  }
  return 0;
}

static int publish_arch_elf(const char *dest, const unsigned char *data, size_t size) {
  int fd = open(dest, O_RDONLY | O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK);
  if (fd >= 0) {
    struct stat st;
    if (!fstat(fd, &st) && S_ISREG(st.st_mode) && (st.st_mode & 0777) == 0700 &&
        st.st_size == (off_t)size) {
      void *old = mmap(NULL, size, PROT_READ, MAP_PRIVATE, fd, 0);
      if (old != MAP_FAILED) {
        int same = !memcmp(old, data, size);
        munmap(old, size);
        if (same) { close(fd); return 0; }
      }
    }
    close(fd);
  }
  // Existing processes can keep using the previous inode during upgrades.
  char tmp[] = ARCH_RUNTIME "/.tmp.XXXXXX";
  fd = mkstemp(tmp);
  if (fd < 0) return -1;
  size_t done = 0;
  while (done < size) {
    ssize_t n = write(fd, data + done, size - done);
    if (n < 0 && errno == EINTR) continue;
    if (n <= 0) break;
    done += n;
  }
  int ok = done == size && !fchmod(fd, 0700) && !fsync(fd);
  if (!close(fd) && ok && !rename(tmp, dest)) return 0;
  int error = errno;
  unlink(tmp);
  errno = error;
  return -1;
}

static int prepare_arch_elf(const char *src, const char *dest, int libc) {
  int fd = open(src, O_RDONLY | O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK);
  if (fd < 0) { perror(src); return 1; }
  struct stat st;
  if (fstat(fd, &st) || !S_ISREG(st.st_mode) || st.st_size <= 0 || st.st_size > 4 * 1024 * 1024) {
    close(fd);
    fprintf(stderr, "garch: invalid Arch ELF\n");
    return 1;
  }
  size_t size = st.st_size;
  unsigned char *data = mmap(NULL, size, PROT_READ | PROT_WRITE, MAP_PRIVATE, fd, 0);
  close(fd);
  if (data == MAP_FAILED) { perror("garch: map Arch ELF"); return 1; }
  int ret = adapt_arch_elf(data, size, libc);
  if (ret) fprintf(stderr, "garch: unsupported Arch glibc for Android: %s\n", src);
  else if ((ret = publish_arch_elf(dest, data, size))) perror("garch: publish Arch ELF");
  munmap(data, size);
  return ret != 0;
}

static int prepare_arch_loader(void) {
  struct stat st;
  if ((mkdir(ARCH_RUNTIME, 0700) && errno != EEXIST) ||
      lstat(ARCH_RUNTIME, &st) || !S_ISDIR(st.st_mode)) {
    fprintf(stderr, "garch: invalid runtime directory\n");
    return 1;
  }
  return prepare_arch_elf(ARCH_ROOT "/usr/lib/libc.so.6", ARCH_RUNTIME "/libc.so.6", 1) ||
         prepare_arch_elf(ARCH_ROOT "/usr/lib/ld-linux-aarch64.so.1", ARCH_LDSO, 0);
}
