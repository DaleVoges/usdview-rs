// JSON output and error handling shared by the shim's translation units.
#pragma once

#include <pxr/pxr.h>
#include <pxr/base/tf/errorMark.h>

#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <stdexcept>
#include <string>
#include <vector>

namespace usdv {

using PXR_NS::TfErrorMark;

// ---------------------------------------------------------------- JSON writer

class Json {
public:
    Json& BeginObject() { Sep(); _s += '{'; _first.push_back(true); return *this; }
    Json& EndObject() { _s += '}'; _first.pop_back(); return *this; }
    Json& BeginArray() { Sep(); _s += '['; _first.push_back(true); return *this; }
    Json& EndArray() { _s += ']'; _first.pop_back(); return *this; }

    Json& Key(const char* k) {
        Sep();
        Str(k);
        _s += ':';
        _afterKey = true;
        return *this;
    }
    Json& Value(const std::string& v) { Sep(); Str(v); return *this; }
    Json& Value(const char* v) { return Value(std::string(v ? v : "")); }
    Json& Value(bool v) { Sep(); _s += v ? "true" : "false"; return *this; }
    Json& Value(double v) {
        Sep();
        if (!std::isfinite(v)) { _s += '0'; return *this; }
        char buf[64];
        std::snprintf(buf, sizeof buf, "%.17g", v);
        _s += buf;
        return *this;
    }
    Json& Value(size_t v) { Sep(); _s += std::to_string(v); return *this; }

    template <class T> Json& KV(const char* k, const T& v) { Key(k); return Value(v); }

    const std::string& str() const { return _s; }

private:
    void Sep() {
        if (_afterKey) { _afterKey = false; return; }
        if (!_first.empty()) {
            if (!_first.back()) _s += ',';
            _first.back() = false;
        }
    }
    void Str(const std::string& v) {
        _s += '"';
        for (unsigned char c : v) {
            switch (c) {
                case '"': _s += "\\\""; break;
                case '\\': _s += "\\\\"; break;
                case '\n': _s += "\\n"; break;
                case '\r': _s += "\\r"; break;
                case '\t': _s += "\\t"; break;
                default:
                    if (c < 0x20) {
                        char buf[8];
                        std::snprintf(buf, sizeof buf, "\\u%04x", c);
                        _s += buf;
                    } else {
                        _s += static_cast<char>(c);
                    }
            }
        }
        _s += '"';
    }

    std::string _s;
    std::vector<bool> _first;
    bool _afterKey = false;
};

inline char* Dup(const std::string& s) {
    char* out = static_cast<char*>(std::malloc(s.size() + 1));
    std::memcpy(out, s.c_str(), s.size() + 1);
    return out;
}

inline char* Error(const std::string& message) {
    Json j;
    j.BeginObject().KV("error", message).EndObject();
    return Dup(j.str());
}

inline std::string CollectErrors(TfErrorMark& mark) {
    std::string out;
    for (auto it = mark.GetBegin(); it != mark.GetEnd(); ++it) {
        if (!out.empty()) out += "\n";
        out += it->GetCommentary();
    }
    mark.Clear();
    return out;
}

// Runs `body`, turning C++ exceptions and posted USD errors into {"error"}.
template <class F> char* Guard(F&& body) {
    TfErrorMark mark;
    try {
        std::string result = body();
        mark.Clear();
        return Dup(result);
    } catch (const std::exception& e) {
        std::string errors = CollectErrors(mark);
        return Error(errors.empty() ? e.what() : std::string(e.what()) + "\n" + errors);
    } catch (...) {
        std::string errors = CollectErrors(mark);
        return Error(errors.empty() ? "unknown C++ exception" : errors);
    }
}

struct QueryError : std::runtime_error {
    using std::runtime_error::runtime_error;
};

}  // namespace usdv
