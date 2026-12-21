#pragma once
#include "rendrix.h"
#include <string_view>
namespace rendrix {
inline void emit(RdxRequest& r, std::string_view text, uint32_t kind=RDX_JSON) noexcept {
    r.emit(r.user, kind, {reinterpret_cast<const uint8_t*>(text.data()), text.size()});
}
}
