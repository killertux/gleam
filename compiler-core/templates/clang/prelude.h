#ifndef PRELUDE_H
#define PRELUDE_H

#include <stdlib.h>

typedef void (*deallocator)(void *);
typedef struct {
  int ref_count;
  deallocator deallocate;
} RefCount;

RefCount *ref_alloc(size_t size, deallocator dealloc);
RefCount *ref_retain(RefCount *ref);
void ref_release(RefCount *ref);
void *ref_data(RefCount *ref);

typedef struct {
  RefCount ref_count;
  char *data;
} String;

String *create_string(const char *str);
String *create_string_with_len(const char *str, size_t len);

typedef struct {
  void *val;
} Gleam_Ok;

typedef struct {
  void *err;
} Gleam_Error;

typedef struct {
  RefCount ref_count;
  int tag;
  union {
    Gleam_Ok ok;
    Gleam_Error error;
  } data;
} Gleam_Result;

#endif
