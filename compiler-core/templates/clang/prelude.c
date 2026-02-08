#include "prelude.h"
#include <string.h>

RefCount *ref_alloc(size_t size, deallocator dealloc) {
  RefCount *ref = malloc(sizeof(RefCount) + size);
  ref->ref_count = 1;
  ref->deallocate = dealloc;
  return ref;
}

RefCount *ref_retain(RefCount *ref) {
  ref->ref_count++;
  return ref;
}

void *ref_data(RefCount *ref) {
  return ref + sizeof(RefCount);
}

void ref_release(RefCount *ref) {
  if (--ref->ref_count == 0) {
    ref->deallocate(ref_data(ref));
    free(ref);
  }
}

String *create_string(const char *str) {
  size_t len = strlen(str);
  return create_string_with_len(str, len);
}

String *create_string_with_len(const char *str, size_t len) {
  String *string = (String*)ref_alloc(len + 1, NULL);
  memcpy(string->data, str, len + 1);
  return string;
}
