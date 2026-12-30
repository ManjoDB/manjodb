// Makes one disk call of a program fail. Loaded into it with LD_PRELOAD.
//
// MANJO_FAIL_IN    counts calls on files whose path starts with this
// MANJO_FAIL_AT    the number of the call that fails, from 1; 0 for none
// MANJO_FAIL_HOW   eio, full, or short: half of a write is done and reported
// MANJO_FAIL_STAY  if set, all later calls fail too
// MANJO_FAIL_END   once there is a file of this name, no call fails
#define _GNU_SOURCE
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/types.h>
#include <sys/uio.h>
#include <unistd.h>

static atomic_long calls;

__attribute__((destructor)) static void end(void) {
  if (getenv("MANJO_FAIL_IN")) fprintf(stderr, "calls %ld\n", atomic_load(&calls));
}

static int in(const char *path) {
  const char *want = getenv("MANJO_FAIL_IN");
  return want && !strncmp(path, want, strlen(want));
}

// 0 to go on, 1 to fail, 2 to do half.
static int turn(const char *call, const char *path) {
  if (!in(path)) return 0;
  long now = atomic_fetch_add(&calls, 1) + 1;
  const char *text = getenv("MANJO_FAIL_AT");
  long at = text ? atol(text) : 0;
  // The first run fails nothing, and says when the file grows.
  if (!at && (!strcmp(call, "reserve") || !strcmp(call, "resize"))) fprintf(stderr, "grows %ld\n", now);
  if (!at || now < at || (now > at && !getenv("MANJO_FAIL_STAY"))) return 0;
  const char *ended = getenv("MANJO_FAIL_END");
  if (ended && !access(ended, F_OK)) return 0;
  if (now == at) fprintf(stderr, "failed %s\n", call);
  const char *how = getenv("MANJO_FAIL_HOW");
  errno = how && !strcmp(how, "full") ? ENOSPC : EIO;
  return how && !strcmp(how, "short") ? 2 : 1;
}

static int turn_fd(const char *call, int fd) {
  char link[64], path[4096];
  snprintf(link, sizeof link, "/proc/self/fd/%d", fd);
  ssize_t length = readlink(link, path, sizeof path - 1);
  if (length < 0) return 0;
  path[length] = 0;
  return turn(call, path);
}

#define NEXT(name) ((__typeof__(&name))dlsym(RTLD_NEXT, #name))

#define WRITE(name, offset)                                              \
  ssize_t name(int fd, const void *data, size_t size, offset at) {       \
    int go = turn_fd("write", fd);                                       \
    if (go == 1 || (go == 2 && size < 2)) return -1;                     \
    return NEXT(name)(fd, data, go ? size / 2 : size, at);               \
  }
WRITE(pwrite, off_t)
WRITE(pwrite64, off64_t)

// Half of a list is its first half of buffers, or half of its only one.
#define LIST(name, offset)                                               \
  ssize_t name(int fd, const struct iovec *list, int count, offset at) { \
    int go = turn_fd("write", fd);                                       \
    if (go == 1) return -1;                                              \
    if (go == 2 && count == 1)                                           \
      return pwrite(fd, list[0].iov_base, list[0].iov_len / 2, at);      \
    return NEXT(name)(fd, list, go ? count / 2 : count, at);             \
  }
LIST(pwritev, off_t)
LIST(pwritev64, off64_t)

#define SIMPLE(call, name, ...)                                          \
    if (turn_fd(call, fd)) return -1;                                    \
    return NEXT(name)(__VA_ARGS__);
ssize_t write(int fd, const void *data, size_t size) { SIMPLE("write", write, fd, data, size) }
ssize_t writev(int fd, const struct iovec *list, int count) { SIMPLE("write", writev, fd, list, count) }
int fsync(int fd) { SIMPLE("flush", fsync, fd) }
int fdatasync(int fd) { SIMPLE("flush", fdatasync, fd) }
int fallocate(int fd, int mode, off_t from, off_t size) { SIMPLE("reserve", fallocate, fd, mode, from, size) }
int fallocate64(int fd, int mode, off64_t from, off64_t size) { SIMPLE("reserve", fallocate64, fd, mode, from, size) }
int ftruncate(int fd, off_t size) { SIMPLE("resize", ftruncate, fd, size) }
int ftruncate64(int fd, off64_t size) { SIMPLE("resize", ftruncate64, fd, size) }

int rename(const char *from, const char *to) {
  if (turn("rename", to)) return -1;
  return NEXT(rename)(from, to);
}
