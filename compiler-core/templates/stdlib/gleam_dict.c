/* C externals for `gleam/dict`. See `gleam_dict.h`.
 *
 * Chained hash table with FNV-1a hashing over the tagged dynamic
 * value's contents. Updates are *functional* — `insert` and `delete`
 * return a *new* dict (sharing the same buckets with the changed
 * one copied). This matches Gleam's persistent-data-structure
 * semantics. (Real persistent hash maps would share more; the v1
 * impl just shallow-copies the bucket array, which is O(n) per
 * write. Acceptable for v1.)
 */
#include "gleam_dict.h"

#include <stdint.h>
#include <string.h>

#define GLEAM_DICT_MIN_CAPACITY 8

typedef struct gleam_dict_entry_s {
    gleam_dynamic_t key;
    gleam_dynamic_t value;
    struct gleam_dict_entry_s *next;
} gleam_dict_entry_t;

struct gleam_dict_s {
    size_t                count;
    size_t                capacity;
    gleam_dict_entry_t  **buckets;
};

/* FNV-1a 64-bit constants. */
#define FNV_OFFSET 0xcbf29ce484222325ULL
#define FNV_PRIME  0x100000001b3ULL

static uint64_t fnv1a_bytes(const void *bytes, size_t len, uint64_t h) {
    const uint8_t *p = (const uint8_t *)bytes;
    for (size_t i = 0; i < len; i++) {
        h ^= p[i];
        h *= FNV_PRIME;
    }
    return h;
}

/* Hash a dynamic value into 64 bits. Same value → same hash; the
 * tag is mixed in so e.g. `Int 1` and `String "1"` don't collide. */
static uint64_t hash_dynamic(gleam_dynamic_t d) {
    uint64_t h = FNV_OFFSET;
    uint8_t tag = (uint8_t)d.tag;
    h = fnv1a_bytes(&tag, sizeof(tag), h);
    switch (d.tag) {
        case GLEAM_DYN_NIL:
            break;
        case GLEAM_DYN_BOOL: {
            uint8_t b = d.as_.bool_value ? 1 : 0;
            h = fnv1a_bytes(&b, sizeof(b), h);
            break;
        }
        case GLEAM_DYN_INT:
            h = fnv1a_bytes(&d.as_.int_value, sizeof(d.as_.int_value), h);
            break;
        case GLEAM_DYN_FLOAT:
            h = fnv1a_bytes(&d.as_.float_value, sizeof(d.as_.float_value), h);
            break;
        case GLEAM_DYN_STRING:
            h = fnv1a_bytes(d.as_.string_value.bytes, d.as_.string_value.len, h);
            break;
        case GLEAM_DYN_BITARRAY:
            /* Hash the bytes window only — bit_offset and bit_size
             * are part of the conceptual value but we'd need the
             * sub-byte tail-mask logic to make it exact. Acceptable
             * collisions for v1. */
            if (d.as_.bitarray_value.raw_buffer) {
                size_t bytes = (d.as_.bitarray_value.bit_size + 7) / 8;
                h = fnv1a_bytes(
                    d.as_.bitarray_value.raw_buffer + d.as_.bitarray_value.bit_offset / 8,
                    bytes,
                    h);
            }
            break;
        case GLEAM_DYN_LIST:
        case GLEAM_DYN_ARRAY:
        case GLEAM_DYN_DICT:
        case GLEAM_DYN_CUSTOM:
            /* Pointer identity. Two semantically-equal lists hash
             * differently — that's a known limitation; structural
             * equality on these would need a full walk. */
            h = fnv1a_bytes(&d.as_.pointer, sizeof(d.as_.pointer), h);
            break;
    }
    return h;
}

static int dynamic_eq(gleam_dynamic_t a, gleam_dynamic_t b) {
    if (a.tag != b.tag) return 0;
    switch (a.tag) {
        case GLEAM_DYN_NIL:    return 1;
        case GLEAM_DYN_BOOL:   return a.as_.bool_value == b.as_.bool_value;
        case GLEAM_DYN_INT:    return a.as_.int_value == b.as_.int_value;
        case GLEAM_DYN_FLOAT:  return a.as_.float_value == b.as_.float_value;
        case GLEAM_DYN_STRING: return gleam_string_eq(a.as_.string_value, b.as_.string_value);
        case GLEAM_DYN_BITARRAY:
            return gleam_bitarray_eq(a.as_.bitarray_value, b.as_.bitarray_value);
        default:
            return a.as_.pointer == b.as_.pointer;
    }
}

static gleam_dict_t alloc_dict(size_t capacity) {
    gleam_dict_t d = (gleam_dict_t)gleam_alloc(sizeof(struct gleam_dict_s));
    d->count = 0;
    d->capacity = capacity;
    d->buckets = (gleam_dict_entry_t **)gleam_alloc(sizeof(gleam_dict_entry_t *) * capacity);
    for (size_t i = 0; i < capacity; i++) d->buckets[i] = 0;
    return d;
}

gleam_dict_t gleam_dict__new(void) {
    return alloc_dict(GLEAM_DICT_MIN_CAPACITY);
}

gleam_int_t gleam_dict__size(gleam_dict_t d) {
    return d ? (gleam_int_t)d->count : 0;
}

gleam_bool_t gleam_dict__has_key(gleam_dict_t d, gleam_dynamic_t key) {
    if (!d) return (gleam_bool_t)0;
    uint64_t h = hash_dynamic(key);
    size_t bucket = h % d->capacity;
    for (gleam_dict_entry_t *e = d->buckets[bucket]; e; e = e->next) {
        if (dynamic_eq(e->key, key)) return (gleam_bool_t)1;
    }
    return (gleam_bool_t)0;
}

/* Functional update — produce a copy of `d` with bucket `bucket`
 * replaced by `new_chain`. All *other* buckets are shared with the
 * source; the modified bucket is a fresh allocation. */
static gleam_dict_t copy_with_bucket_chain(
    gleam_dict_t src, size_t bucket, gleam_dict_entry_t *new_chain, size_t new_count
) {
    gleam_dict_t out = alloc_dict(src->capacity);
    out->count = new_count;
    for (size_t i = 0; i < src->capacity; i++) {
        out->buckets[i] = (i == bucket) ? new_chain : src->buckets[i];
    }
    return out;
}

static gleam_dict_t rehash_into(gleam_dict_t src, size_t new_capacity) {
    gleam_dict_t out = alloc_dict(new_capacity);
    out->count = src->count;
    for (size_t i = 0; i < src->capacity; i++) {
        for (gleam_dict_entry_t *e = src->buckets[i]; e; e = e->next) {
            uint64_t h = hash_dynamic(e->key);
            size_t bucket = h % new_capacity;
            gleam_dict_entry_t *clone = (gleam_dict_entry_t *)gleam_alloc(sizeof(*clone));
            clone->key = e->key;
            clone->value = e->value;
            clone->next = out->buckets[bucket];
            out->buckets[bucket] = clone;
        }
    }
    return out;
}

gleam_dict_t gleam_dict__insert(gleam_dict_t d, gleam_dynamic_t key, gleam_dynamic_t value) {
    if (!d) d = gleam_dict__new();
    uint64_t h = hash_dynamic(key);
    size_t bucket = h % d->capacity;

    /* Build the new chain: existing entries except for any
     * matching the new key (which is replaced), plus a new head
     * carrying the new pair. */
    gleam_dict_entry_t *new_head = (gleam_dict_entry_t *)gleam_alloc(sizeof(*new_head));
    new_head->key = key;
    new_head->value = value;
    new_head->next = 0;

    int replaced = 0;
    gleam_dict_entry_t *cursor = new_head;
    for (gleam_dict_entry_t *e = d->buckets[bucket]; e; e = e->next) {
        if (dynamic_eq(e->key, key)) { replaced = 1; continue; }
        gleam_dict_entry_t *clone = (gleam_dict_entry_t *)gleam_alloc(sizeof(*clone));
        clone->key = e->key;
        clone->value = e->value;
        clone->next = 0;
        cursor->next = clone;
        cursor = clone;
    }

    size_t new_count = d->count + (replaced ? 0 : 1);
    gleam_dict_t out = copy_with_bucket_chain(d, bucket, new_head, new_count);

    /* Grow if load factor exceeds 0.75. */
    if (out->count * 4 > out->capacity * 3) {
        return rehash_into(out, out->capacity * 2);
    }
    return out;
}

gleam_dict_t gleam_dict__delete(gleam_dict_t d, gleam_dynamic_t key) {
    if (!d) return gleam_dict__new();
    uint64_t h = hash_dynamic(key);
    size_t bucket = h % d->capacity;
    gleam_dict_entry_t *new_chain = 0;
    gleam_dict_entry_t *tail = 0;
    int removed = 0;
    for (gleam_dict_entry_t *e = d->buckets[bucket]; e; e = e->next) {
        if (dynamic_eq(e->key, key)) { removed = 1; continue; }
        gleam_dict_entry_t *clone = (gleam_dict_entry_t *)gleam_alloc(sizeof(*clone));
        clone->key = e->key;
        clone->value = e->value;
        clone->next = 0;
        if (!new_chain) new_chain = clone;
        else tail->next = clone;
        tail = clone;
    }
    if (!removed) return d;
    return copy_with_bucket_chain(d, bucket, new_chain, d->count - 1);
}

gleam_dynamic_t gleam_dict__fold(
    gleam_dict_t d, gleam_dynamic_t initial, gleam_closure_t step
) {
    gleam_dynamic_t acc = initial;
    if (!d) return acc;
    for (size_t i = 0; i < d->capacity; i++) {
        for (gleam_dict_entry_t *e = d->buckets[i]; e; e = e->next) {
            acc = gleam_closure_invoke_dynamic_3(step, acc, e->key, e->value);
        }
    }
    return acc;
}

gleam_dict_t gleam_dict__map_values(
    gleam_dict_t d, gleam_closure_t mapper
) {
    if (!d) return gleam_dict__new();
    gleam_dict_t out = alloc_dict(d->capacity);
    out->count = d->count;
    for (size_t i = 0; i < d->capacity; i++) {
        gleam_dict_entry_t *tail = 0;
        for (gleam_dict_entry_t *e = d->buckets[i]; e; e = e->next) {
            gleam_dict_entry_t *clone = (gleam_dict_entry_t *)gleam_alloc(sizeof(*clone));
            clone->key = e->key;
            clone->value = gleam_closure_invoke_dynamic_2(mapper, e->key, e->value);
            clone->next = 0;
            if (!tail) out->buckets[i] = clone;
            else tail->next = clone;
            tail = clone;
        }
    }
    return out;
}

gleam_extern_result__gleam_dynamic_t__nil_t gleam_dict__get(gleam_dict_t d, gleam_dynamic_t key) {
    gleam_extern_result__gleam_dynamic_t__nil_t r;
    r.is_ok = 0;
    r.err_value = gleam_nil;
    /* Initialise ok_value to a Nil dynamic so it's always defined. */
    r.ok_value = (gleam_dynamic_t){ .tag = GLEAM_DYN_NIL, .as_ = { .pointer = 0 } };
    if (!d) return r;
    uint64_t h = hash_dynamic(key);
    size_t bucket = h % d->capacity;
    for (gleam_dict_entry_t *e = d->buckets[bucket]; e; e = e->next) {
        if (dynamic_eq(e->key, key)) {
            r.is_ok = 1;
            r.ok_value = e->value;
            return r;
        }
    }
    return r;
}
