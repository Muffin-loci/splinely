/* Test plugin for the v1 C ABI: "echo" returns the project unchanged, "rename"
 * replaces the first "name" value, "garbage" returns invalid JSON, "flood"
 * writes until the host refuses. Build: cc -shared -fPIC -o libecho.so echo_plugin.c */
#include <string.h>
#include "splinely_plugin.h"

static int32_t run(const uint8_t *in, size_t len, const char *command, SplinelyWrite write, void *ctx) {
    if (strcmp(command, "echo") == 0) return write(ctx, in, len);
    if (strcmp(command, "garbage") == 0) return write(ctx, (const uint8_t *)"{not json", 9);
    if (strcmp(command, "flood") == 0) {
        static uint8_t chunk[65536];
        memset(chunk, ' ', sizeof chunk);
        for (int i = 0; i < 1000; i++) if (write(ctx, chunk, sizeof chunk) != 0) return 7;
        return 0;
    }
    if (strcmp(command, "rename") == 0) {
        const char *key = "\"name\":";
        size_t k = strlen(key);
        for (size_t i = 0; i + k < len; i++) {
            if (memcmp(in + i, key, k) == 0) {
                size_t j = i + k;
                while (j < len && in[j] == ' ') j++;
                if (j >= len || in[j] != '"') return 3;
                size_t end = j + 1;
                while (end < len && in[end] != '"') end++;
                if (end >= len) return 3;
                if (write(ctx, in, j) != 0) return 4;
                if (write(ctx, (const uint8_t *)"\"Renamed by native plugin\"", 26) != 0) return 4;
                return write(ctx, in + end + 1, len - end - 1);
            }
        }
        return 5;
    }
    return 2;
}

static const SplinelyPluginInfo INFO = {
    SPLINELY_PLUGIN_ABI, sizeof(SplinelyPluginInfo),
    "echo", "Echo test plugin", "1.0.0", "echo,rename,garbage,flood", run,
};

const SplinelyPluginInfo *splinely_plugin_v1(void) { return &INFO; }
