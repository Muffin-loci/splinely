/* Splinely native plugin C ABI, version 1.
 *
 * A plugin is a shared library (.so/.dylib/.dll) exporting exactly one entry
 * point, `splinely_plugin_v1`, that returns a pointer to a static
 * SplinelyPluginInfo. The host checks abi_version and struct_size before it
 * calls anything else (the version handshake).
 *
 * Plugins are NATIVE CODE WITH THE HOST'S FULL RIGHTS. Splinely loads one only
 * after the user pinned its SHA-256 (`splinely-cli native-plugin trust`) and
 * only on an explicit command; it never loads plugins automatically, from a
 * project file or from a plugin folder. Loading a library already runs its
 * constructors, so the consent and hash check happen before dlopen.
 *
 * Data flow: the host passes the current project as UTF-8 JSON (not NUL
 * terminated) and a NUL-terminated command name. The plugin writes its result
 * (a complete project as JSON) through `write`; the host owns that buffer,
 * caps it at 8 MiB and strictly validates the result before using it. No
 * memory allocated by the plugin crosses the boundary.
 */
#ifndef SPLINELY_PLUGIN_H
#define SPLINELY_PLUGIN_H
#include <stddef.h>
#include <stdint.h>

#define SPLINELY_PLUGIN_ABI 1u

/* Returns 0 on success, nonzero when the host refuses more bytes. */
typedef int32_t (*SplinelyWrite)(void *context, const uint8_t *bytes, size_t length);

typedef struct SplinelyPluginInfo {
    uint32_t abi_version;          /* SPLINELY_PLUGIN_ABI */
    uint32_t struct_size;          /* sizeof(SplinelyPluginInfo) */
    const char *id;                /* [A-Za-z_][A-Za-z0-9_.-]*, at most 64 bytes */
    const char *name;              /* UTF-8, at most 128 bytes */
    const char *version;           /* UTF-8, at most 32 bytes */
    const char *commands;          /* comma-separated command names, at most 512 bytes */
    /* Returns 0 on success; any other value is an error code shown to the user. */
    int32_t (*run)(const uint8_t *project_json, size_t project_length,
                   const char *command, SplinelyWrite write, void *write_context);
} SplinelyPluginInfo;

const SplinelyPluginInfo *splinely_plugin_v1(void);

#endif
