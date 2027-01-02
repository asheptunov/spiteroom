#define _DARWIN_C_SOURCE
#define _POSIX_C_SOURCE 200809L
#include "../DropCopy.h"
#include <assert.h>
#include <stdio.h>
#include <string.h>

struct Cancellation {
    const char *destination;
    bool immediate;
    bool after_write;
    bool saw_partial;
};

static bool cancelled(void *context) {
    struct Cancellation *state = context;
    if (state->immediate) return true;
    struct stat info;
    if (state->after_write && stat(state->destination, &info) == 0 && info.st_size > 0) {
        state->saw_partial = true;
        return true;
    }
    return false;
}

int main(void) {
    char root[] = "/tmp/spiteroom-drop-copy-XXXXXX";
    assert(mkdtemp(root));
    char source[256], destination[256], symlink_path[256];
    snprintf(source, sizeof(source), "%s/source.dng", root);
    snprintf(destination, sizeof(destination), "%s/destination.dng", root);
    snprintf(symlink_path, sizeof(symlink_path), "%s/linked.dng", root);
    unsigned char block[1024];
    memset(block, 0x5a, sizeof(block));
    FILE *input = fopen(source, "wb");
    assert(input);
    for (int index = 0; index < 1024; index++) assert(fwrite(block, sizeof(block), 1, input) == 1);
    assert(fclose(input) == 0);

    struct Cancellation state = { .destination = destination, .immediate = true };
    assert(!spiteroom_copy_drop_file(source, destination, cancelled, &state));
    assert(access(destination, F_OK) != 0);

    state.immediate = false;
    state.after_write = true;
    assert(!spiteroom_copy_drop_file(source, destination, cancelled, &state));
    assert(state.saw_partial);
    assert(access(destination, F_OK) != 0);

    state.after_write = false;
    assert(spiteroom_copy_drop_file(source, destination, cancelled, &state));
    // Failed exclusive publication cannot replace a previous transfer.
    assert(!spiteroom_copy_drop_file(source, destination, cancelled, &state));
    input = fopen(source, "rb");
    FILE *output = fopen(destination, "rb");
    assert(input && output);
    unsigned char copied[1024];
    for (int index = 0; index < 1024; index++) {
        assert(fread(block, sizeof(block), 1, input) == 1);
        assert(fread(copied, sizeof(copied), 1, output) == 1);
        assert(memcmp(block, copied, sizeof(block)) == 0);
    }
    assert(fgetc(input) == EOF && fgetc(output) == EOF);
    assert(fclose(input) == 0 && fclose(output) == 0);
    assert(unlink(destination) == 0);
    assert(symlink(source, symlink_path) == 0);
    assert(!spiteroom_copy_drop_file(symlink_path, destination, cancelled, &state));
    assert(access(destination, F_OK) != 0);
    assert(unlink(symlink_path) == 0 && unlink(source) == 0 && rmdir(root) == 0);
    puts("drop-copy: cancellation, exclusive copy and symlink checks passed");
}
