#pragma once
#include <stdint.h>
#include <stddef.h>
#ifdef RDX_STATIC
#define RDX_EXPORT
#elif defined(_WIN32)
#define RDX_EXPORT __declspec(dllexport)
#else
#define RDX_EXPORT __attribute__((visibility("default")))
#endif
#ifdef __cplusplus
extern "C" {
#endif
enum { RDX_DESCRIBE, RDX_OPEN, RDX_CALL, RDX_CLOSE };
enum { RDX_JSON, RDX_BYTES, RDX_ERROR, RDX_EVENT, RDX_HANDLE_OPEN, RDX_HANDLE_CLOSE };
typedef struct { const uint8_t *data; size_t len; } RdxSlice;
typedef struct {
    uint32_t abi, size, op, index;
    void *instance;
    RdxSlice args, bytes;
    void *user;
    void (*emit)(void *,uint32_t,RdxSlice);
    uint32_t (*cancelled)(void *);
    uint64_t capabilities;
} RdxRequest;
/* Check abi == 1 and size >= sizeof(RdxRequest) before any other access.
 * DESCRIBE emits one UTF-8 JSON schema. OPEN sets a non-null session instance.
 * CALL may run concurrently on any thread. args is a JSON array. bytes.data
 * is NULL if absent. Emit exactly one JSON/BYTES result or ERROR object.
 * EVENT is best effort. All slices, requests and callbacks are borrowed only
 * for this call. Invoke callbacks on this thread only, never retain or free
 * host pointers. emit copies before returning. CLOSE frees the instance once
 * after the last call on any thread. No exceptions across this boundary.
 * Return zero on success. Extensions append fields, never reorder them. */
RDX_EXPORT int32_t rendrix_module_v1(RdxRequest *);
#ifdef __cplusplus
}
#endif
