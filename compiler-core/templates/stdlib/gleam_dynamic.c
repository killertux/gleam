/* C externals for `gleam/dynamic`. See `gleam_dynamic.h`. */
#include "gleam_dynamic.h"
#include "gleam_dict.h"

gleam_string_t gleam_dynamic__classify(gleam_dynamic_t d) {
    switch (d.tag) {
        case GLEAM_DYN_NIL:      return GLEAM_STRING_LITERAL("Nil");
        case GLEAM_DYN_BOOL:     return GLEAM_STRING_LITERAL("Bool");
        case GLEAM_DYN_INT:      return GLEAM_STRING_LITERAL("Int");
        case GLEAM_DYN_FLOAT:    return GLEAM_STRING_LITERAL("Float");
        case GLEAM_DYN_STRING:   return GLEAM_STRING_LITERAL("String");
        case GLEAM_DYN_BITARRAY: return GLEAM_STRING_LITERAL("BitArray");
        case GLEAM_DYN_LIST:     return GLEAM_STRING_LITERAL("List");
        case GLEAM_DYN_ARRAY:    return GLEAM_STRING_LITERAL("List");
        case GLEAM_DYN_DICT:     return GLEAM_STRING_LITERAL("Dict");
        case GLEAM_DYN_CUSTOM:   return GLEAM_STRING_LITERAL("CustomType");
    }
    return GLEAM_STRING_LITERAL("Unknown");
}

/* Layout-compatible with the user codegen's tuple + list typedefs:
 *
 *   typedef struct gleam_tuple2_gleam_dynamic_t_gleam_dynamic_t {
 *       gleam_dynamic_t _0;
 *       gleam_dynamic_t _1;
 *   } gleam_tuple2_gleam_dynamic_t_gleam_dynamic_t;
 *
 *   struct gleam_list_gleam_tuple2_gleam_dynamic_t_gleam_dynamic_t {
 *       gleam_tuple2_gleam_dynamic_t_gleam_dynamic_t head;
 *       struct gleam_list_... *tail;
 *   };
 *
 * We redeclare here in our own TU (cross-TU layout compatibility per
 * C11 §6.2.7). */
struct entry_tuple {
    gleam_dynamic_t _0;
    gleam_dynamic_t _1;
};
struct gleam_list_gleam_tuple2_gleam_dynamic_t_gleam_dynamic_t {
    struct entry_tuple head;
    struct gleam_list_gleam_tuple2_gleam_dynamic_t_gleam_dynamic_t *tail;
};

gleam_dynamic_t gleam_dynamic__bool(gleam_bool_t a) {
    gleam_dynamic_t d;
    d.tag = GLEAM_DYN_BOOL;
    d.as_.bool_value = a;
    return d;
}

gleam_dynamic_t gleam_dynamic__int(gleam_int_t a) {
    gleam_dynamic_t d;
    d.tag = GLEAM_DYN_INT;
    d.as_.int_value = a;
    return d;
}

gleam_dynamic_t gleam_dynamic__float(gleam_float_t a) {
    gleam_dynamic_t d;
    d.tag = GLEAM_DYN_FLOAT;
    d.as_.float_value = a;
    return d;
}

gleam_dynamic_t gleam_dynamic__string(gleam_string_t a) {
    gleam_dynamic_t d;
    d.tag = GLEAM_DYN_STRING;
    d.as_.string_value = a;
    return d;
}

gleam_dynamic_t gleam_dynamic__bit_array(gleam_bitarray_t a) {
    gleam_dynamic_t d;
    d.tag = GLEAM_DYN_BITARRAY;
    d.as_.bitarray_value = a;
    return d;
}

gleam_dynamic_t gleam_dynamic__nil(void) {
    gleam_dynamic_t d;
    d.tag = GLEAM_DYN_NIL;
    d.as_.pointer = 0;
    return d;
}

gleam_dynamic_t gleam_dynamic__list(struct gleam_list_gleam_dynamic_t *a) {
    gleam_dynamic_t d;
    d.tag = GLEAM_DYN_LIST;
    d.as_.pointer = a;
    return d;
}

gleam_dynamic_t gleam_dynamic__array(struct gleam_list_gleam_dynamic_t *a) {
    gleam_dynamic_t d;
    d.tag = GLEAM_DYN_ARRAY;
    d.as_.pointer = a;
    return d;
}

gleam_extern_result__int__int_t gleam_dynamic__dynamic_int(gleam_dynamic_t d) {
    gleam_extern_result__int__int_t r;
    if (d.tag == GLEAM_DYN_INT) {
        r.is_ok = 1; r.ok_value = d.as_.int_value; r.err_value = 0;
    } else {
        r.is_ok = 0; r.ok_value = 0; r.err_value = 0;
    }
    return r;
}

gleam_extern_result__float__float_t gleam_dynamic__dynamic_float(gleam_dynamic_t d) {
    gleam_extern_result__float__float_t r;
    if (d.tag == GLEAM_DYN_FLOAT) {
        r.is_ok = 1; r.ok_value = d.as_.float_value; r.err_value = 0.0;
    } else {
        r.is_ok = 0; r.ok_value = 0.0; r.err_value = 0.0;
    }
    return r;
}

gleam_extern_result__bitarray__bitarray_t gleam_dynamic__dynamic_bit_array(gleam_dynamic_t d) {
    gleam_extern_result__bitarray__bitarray_t r;
    gleam_bitarray_t empty = { .bit_size = 0, .bit_offset = 0, .byte_size = 0, .raw_buffer = 0 };
    if (d.tag == GLEAM_DYN_BITARRAY) {
        r.is_ok = 1; r.ok_value = d.as_.bitarray_value; r.err_value = empty;
    } else {
        r.is_ok = 0; r.ok_value = empty; r.err_value = empty;
    }
    return r;
}

gleam_extern_result__string__string_t gleam_dynamic__dynamic_string(gleam_dynamic_t d) {
    gleam_extern_result__string__string_t r;
    gleam_string_t empty = (gleam_string_t){ .len = 0, .bytes = (const uint8_t*)"" };
    if (d.tag == GLEAM_DYN_STRING) {
        r.is_ok = 1; r.ok_value = d.as_.string_value; r.err_value = empty;
    } else {
        r.is_ok = 0; r.ok_value = empty; r.err_value = empty;
    }
    return r;
}

gleam_dynamic_t gleam_dynamic__properties(
    struct gleam_list_gleam_tuple2_gleam_dynamic_t_gleam_dynamic_t *entries
) {
    gleam_dict_t d = gleam_dict__new();
    for (struct gleam_list_gleam_tuple2_gleam_dynamic_t_gleam_dynamic_t *e = entries;
         e != 0;
         e = e->tail)
    {
        d = gleam_dict__insert(d, e->head._0, e->head._1);
    }
    gleam_dynamic_t result;
    result.tag = GLEAM_DYN_DICT;
    result.as_.pointer = (void *)d;
    return result;
}

gleam_dynamic_t gleam_closure_invoke_dynamic_2(
    gleam_closure_t c, gleam_dynamic_t a0, gleam_dynamic_t a1
) {
    typedef gleam_dynamic_t (*thunk_t)(void*, gleam_dynamic_t, gleam_dynamic_t);
    return ((thunk_t)c.fn)(c.env, a0, a1);
}

gleam_dynamic_t gleam_closure_invoke_dynamic_3(
    gleam_closure_t c, gleam_dynamic_t a0, gleam_dynamic_t a1, gleam_dynamic_t a2
) {
    typedef gleam_dynamic_t (*thunk_t)(void*, gleam_dynamic_t, gleam_dynamic_t, gleam_dynamic_t);
    return ((thunk_t)c.fn)(c.env, a0, a1, a2);
}
