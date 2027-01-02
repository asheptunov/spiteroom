#define _DARWIN_C_SOURCE
#define _POSIX_C_SOURCE 200809L
#include "../DropCopy.h"
#include "../DropAdmission.h"
#include <pthread.h>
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

static void *try_admit(void *context) {
    SpiteroomDropAdmission *gate = context;
    if (spiteroom_drop_admit(gate)) spiteroom_drop_leave(gate);
    return NULL;
}

static void test_admission(void) {
    SpiteroomDropAdmission old, next;
    spiteroom_drop_admission_init(&old);
    // A provider that never responds has reserved no local work.
    assert(spiteroom_drop_seal(&old));
    assert(spiteroom_drop_is_drained(&old));
    spiteroom_drop_admission_init(&next);
    assert(spiteroom_drop_admit(&next));
    // A late callback belongs to its own sealed gate, even during a retry.
    assert(!spiteroom_drop_admit(&old));
    assert(spiteroom_drop_is_drained(&old));
    assert(!spiteroom_drop_is_sealed(&next));
    assert(spiteroom_drop_seal(&next));
    assert(!spiteroom_drop_is_drained(&next));
    assert(!spiteroom_drop_admit(&next));
    spiteroom_drop_leave(&next);
    assert(spiteroom_drop_is_drained(&next));

    // Exercise the callback/seal race with actual concurrent admissions. The
    // gate must drain regardless of which thread linearizes first.
    for (int attempt = 0; attempt < 100; attempt++) {
        SpiteroomDropAdmission gate;
        spiteroom_drop_admission_init(&gate);
        pthread_t callback;
        assert(pthread_create(&callback, NULL, try_admit, &gate) == 0);
        assert(spiteroom_drop_seal(&gate));
        assert(pthread_join(callback, NULL) == 0);
        assert(!spiteroom_drop_admit(&gate));
        assert(spiteroom_drop_is_drained(&gate));
    }
}

int main(void) {
    test_admission();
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
    puts("drop-copy: admission, cancellation, exclusive copy and symlink checks passed");
}
