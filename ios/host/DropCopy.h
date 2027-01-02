#pragma once
#include <stdbool.h>
#include <errno.h>
#include <fcntl.h>
#include <sys/stat.h>
#include <unistd.h>
#include <stdlib.h>

// Use a bounded buffer and check cancellation before starting and between
// reads and writes. The destination is owned only after an exclusive create.
static inline bool spiteroom_copy_drop_file(const char *source, const char *destination,
    bool (*cancelled)(void *), void *context) {
    if (cancelled(context)) return false;
    int input = open(source, O_RDONLY | O_NOFOLLOW | O_NONBLOCK);
    if (input < 0) return false;
    struct stat info;
    if (fstat(input, &info) != 0 || !S_ISREG(info.st_mode) || cancelled(context)) {
        close(input);
        return false;
    }
    int output = open(destination, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW, 0600);
    if (output < 0) {
        close(input);
        return false;
    }
    const size_t capacity = 256 * 1024;
    char *buffer = malloc(capacity);
    bool complete = false;
    while (buffer != NULL && !cancelled(context)) {
        ssize_t count = read(input, buffer, capacity);
        if (count < 0 && errno == EINTR) continue;
        if (count < 0) break;
        if (count == 0) {
            complete = true;
            break;
        }
        ssize_t offset = 0;
        while (offset < count && !cancelled(context)) {
            ssize_t written = write(output, buffer + offset, (size_t)(count - offset));
            if (written < 0 && errno == EINTR) continue;
            if (written <= 0) break;
            offset += written;
        }
        if (offset != count) break;
    }
    free(buffer);
    if (complete) {
#if defined(__APPLE__)
        struct timespec times[2] = {info.st_atimespec, info.st_mtimespec};
#else
        struct timespec times[2] = {info.st_atim, info.st_mtim};
#endif
        (void)futimens(output, times);
    }
    close(input);
    if (close(output) != 0) complete = false;
    complete = complete && !cancelled(context);
    if (!complete) unlink(destination);
    return complete;
}
