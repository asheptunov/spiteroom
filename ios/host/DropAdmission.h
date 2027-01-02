#pragma once
#include <stdbool.h>
#include <stdint.h>
#include <stdatomic.h>

// The sealed bit and outstanding local-copy count must share one atomic
// state. A callback either joins before cancellation or never touches disk.
typedef struct {
    atomic_uint_fast64_t state;
} SpiteroomDropAdmission;

#define SPITEROOM_DROP_SEALED (UINT64_C(1) << 63)

static inline void spiteroom_drop_admission_init(SpiteroomDropAdmission *gate) {
    atomic_init(&gate->state, 0);
}

static inline bool spiteroom_drop_admit(SpiteroomDropAdmission *gate) {
    uint_fast64_t state = atomic_load(&gate->state);
    while ((state & SPITEROOM_DROP_SEALED) == 0) {
        if (atomic_compare_exchange_weak(&gate->state, &state, state + 1)) return true;
    }
    return false;
}

static inline bool spiteroom_drop_seal(SpiteroomDropAdmission *gate) {
    return (atomic_fetch_or(&gate->state, SPITEROOM_DROP_SEALED) & SPITEROOM_DROP_SEALED) == 0;
}

static inline bool spiteroom_drop_is_sealed(SpiteroomDropAdmission *gate) {
    return (atomic_load(&gate->state) & SPITEROOM_DROP_SEALED) != 0;
}

static inline void spiteroom_drop_leave(SpiteroomDropAdmission *gate) {
    atomic_fetch_sub(&gate->state, 1);
}

static inline bool spiteroom_drop_is_drained(SpiteroomDropAdmission *gate) {
    return atomic_load(&gate->state) == SPITEROOM_DROP_SEALED;
}
