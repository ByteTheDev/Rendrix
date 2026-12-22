#include "rendrix.h"
#include <stdlib.h>
#include <string.h>

int32_t rendrix_module_v1(RdxRequest *r) {
    if (!r || r->abi != 1 || r->size < sizeof(*r)) return -1;
    const char *response;
    switch (r->op) {
    case RDX_DESCRIBE:
        response = "{\"abi\":1,\"exports\":[{\"name\":\"answer\",\"args\":[],\"result\":\"number\",\"async\":false}]}";
        break;
    case RDX_OPEN:
        r->instance = malloc(1);
        return r->instance ? 0 : -1;
    case RDX_CLOSE:
        free(r->instance);
        return 0;
    case RDX_CALL:
        if (r->index || r->args.len != 2 || memcmp(r->args.data, "[]", 2)) return -1;
        response = "42";
        break;
    default: return -1;
    }
    RdxSlice data = { (const uint8_t *)response, strlen(response) };
    r->emit(r->user, RDX_JSON, data);
    return 0;
}
