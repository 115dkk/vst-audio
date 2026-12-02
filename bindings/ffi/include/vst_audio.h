/*
 * Hand-written C99 interface to the vst-audio C ABI, version 3.
 *
 * Typical calling sequence:
 * 1. Create a VstaHost with vsta_host_new.
 * 2. Optionally register alternate runtime workers with
 *    vsta_host_add_runtime_worker before scanning or loading.
 * 3. Scan a plugin with vsta_host_scan, inspect the returned class list, and
 *    release that list with vsta_class_list_free.
 * 4. Load one class with vsta_host_load and inspect it with vsta_plugin_info.
 * 5. For realtime audio, transfer the endpoint with vsta_plugin_take_blocks
 *    and call vsta_blocks_process_f32 or vsta_blocks_process_f64.
 * 6. For control-thread rendering, leave the endpoint on the plugin and call
 *    vsta_plugin_process_f32 or vsta_plugin_process_f64.
 * 7. List and set parameters through vsta_plugin_parameters and
 *    vsta_plugin_set_parameter; free each parameter list after use.
 * 8. Save or restore opaque state through the VstaBytes accessors.
 * 9. Open and close the worker-owned editor from the control thread.
 * 10. Release bytes and lists when done, stop processing and free the block
 *     endpoint, then free the plugin and finally the host.
 *
 * On Unix, a write to a dead worker never raises SIGPIPE in the host process,
 * whatever SIGPIPE's process-wide disposition is. The library does not change
 * that disposition or install a handler, and leaves no SIGPIPE pending on a
 * thread it does not own. Worker death is reported through the existing error
 * and event channels only.
 *
 * Byte strings are UTF-8 pointer-and-length pairs and are not NUL-terminated.
 * Error text and error kinds are per-thread; read them on the calling thread
 * before making another ABI call there. Only the two vsta_blocks_process_*
 * functions have a no-allocation/no-lock/no-wait guarantee during normal
 * execution and are realtime-safe.
 */

#ifndef VST_AUDIO_H
#define VST_AUDIO_H

#include <stddef.h>
#include <stdint.h>

#define VSTA_ABI_VERSION 3u

#define VSTA_OK 0
#define VSTA_INVALID_ARGUMENT 1
#define VSTA_START 2
#define VSTA_RENDER 3
#define VSTA_REQUEST_TIMEOUT 4
#define VSTA_FAILED 5
#define VSTA_PANIC 6

#define VSTA_BLOCK_DELIVERED 0
#define VSTA_BLOCK_MISSED 1
#define VSTA_BLOCK_INVALID_BUFFER 2

#define VSTA_PLUGIN_FORMAT_AUTO 0
#define VSTA_PLUGIN_FORMAT_VST2 1
#define VSTA_PLUGIN_FORMAT_VST3 2

#define VSTA_SAMPLE_FORMAT_F32 0
#define VSTA_SAMPLE_FORMAT_F64 1

#define VSTA_RUNTIME_NATIVE 0u
#define VSTA_RUNTIME_LINUX_GLIBC 1u
#define VSTA_RUNTIME_WINDOWS 2u

#define VSTA_ARCHITECTURE_X86 0u
#define VSTA_ARCHITECTURE_X86_64 1u
#define VSTA_ARCHITECTURE_AARCH64 2u

#ifdef __cplusplus
extern "C" {
#endif

typedef struct VstaHost VstaHost;
typedef struct VstaPlugin VstaPlugin;
typedef struct VstaBlocks VstaBlocks;
typedef struct VstaClassList VstaClassList;
typedef struct VstaParameterList VstaParameterList;
typedef struct VstaBytes VstaBytes;

typedef struct VstaUtf8 {
    const uint8_t *data;
    size_t len;
} VstaUtf8;

typedef struct VstaEnvPair {
    const uint8_t *key;
    size_t key_len;
    const uint8_t *value;
    size_t value_len;
} VstaEnvPair;

typedef struct VstaClassInfo {
    uint8_t id[16];
    const uint8_t *name;
    size_t name_len;
    const uint8_t *vendor;
    size_t vendor_len;
    const uint8_t *category;
    size_t category_len;
} VstaClassInfo;

typedef struct VstaPluginInfo {
    uint32_t input_channels;
    uint32_t output_channels;
    uint32_t sample_rate;
    uint32_t block_size;
    int32_t sample_format;
    uint32_t latency;
} VstaPluginInfo;

typedef struct VstaBlocksInfo {
    uint32_t input_channels;
    uint32_t output_channels;
    uint32_t quantum;
    uint32_t depth;
    int32_t sample_format;
    uint32_t plugin_latency;
    size_t total_latency;
} VstaBlocksInfo;

typedef struct VstaParameter {
    uint32_t id;
    const uint8_t *name;
    size_t name_len;
    const uint8_t *unit;
    size_t unit_len;
    double value;
    double default_value;
    uint8_t has_default;
    uint32_t steps;
    uint8_t has_steps;
    uint8_t automatable;
    uint8_t read_only;
    uint8_t hidden;
} VstaParameter;

/* Returns VSTA_ABI_VERSION. It owns no storage and has no stated threading
 * restriction. No realtime-safety guarantee is made for this call. */
uint32_t vsta_abi_version(void);

/* Copies the calling thread's last UTF-8 error message without a trailing NUL.
 * A null buffer with zero capacity queries its full length. Otherwise buf must
 * hold cap writable bytes; at most cap bytes are copied and the full length is
 * returned. A null buffer with nonzero capacity returns 0 and replaces the
 * thread's error. This call allocates and is not realtime-safe. */
size_t vsta_last_error(uint8_t *buf, size_t cap);

/* Copies the calling thread's last UTF-8 error-kind string. Buffer, length,
 * failure, ownership, and realtime rules are the same as vsta_last_error. */
size_t vsta_last_error_kind(uint8_t *buf, size_t cap);

/* Creates a host for the UTF-8 worker path and writes its owned handle to out.
 * Release it once with vsta_host_free. The byte range and out slot must remain
 * valid and exclusive for the call. Returns VSTA_OK or an error status, which
 * sets this thread's last error and kind. This call allocates and is not
 * realtime-safe. */
int32_t vsta_host_new(const uint8_t *worker, size_t worker_len, VstaHost **out);

/* Adds or replaces the worker command for a runtime/architecture pair. program,
 * every prefix argument, and every environment key/value are UTF-8 ranges.
 * A null value with value_len == 0 removes that key. host must be live and
 * exclusively accessible; all arrays and nested ranges must remain readable
 * during the call. Returns VSTA_OK or an error status and sets the per-thread
 * error on failure. This call allocates and is not realtime-safe. */
int32_t vsta_host_add_runtime_worker(VstaHost *host,
                                     uint32_t runtime,
                                     uint32_t architecture,
                                     const uint8_t *program,
                                     size_t program_len,
                                     const VstaUtf8 *prefix_args,
                                     size_t prefix_args_len,
                                     const VstaEnvPair *env_pairs,
                                     size_t env_pairs_len);

/* Releases a host returned by vsta_host_new; null is a no-op. A non-null handle
 * is consumed and no other call may use or free it concurrently. A caught panic
 * is recorded in this thread's last error. Deallocation is not realtime-safe. */
void vsta_host_free(VstaHost *host);

/* Scans the UTF-8 plugin path. format is a VSTA_PLUGIN_FORMAT_* code and a
 * nonzero sandboxed value requests sandboxing. The live host and path must not
 * be freed during the call; out must be exclusive. On success out owns a class
 * list released by vsta_class_list_free. Returns a status and sets per-thread
 * error details on failure. Scanning is not realtime-safe. */
int32_t vsta_host_scan(const VstaHost *host,
                       const uint8_t *path,
                       size_t path_len,
                       int32_t format,
                       uint8_t sandboxed,
                       VstaClassList **out);

/* Returns the number of entries in a live class list. The list must not be freed
 * concurrently. Failure returns 0 and sets this thread's last error and kind,
 * so zero can also be a valid length. No realtime-safety guarantee is made. */
size_t vsta_class_list_len(const VstaClassList *list);

/* Writes one class description from a live list. Its name, vendor, and category
 * are borrowed UTF-8 ranges valid only while the list remains live. out must be
 * exclusive and the list must not be freed during the call. Returns a status
 * and sets per-thread error details on failure. No realtime-safety guarantee is
 * made. */
int32_t vsta_class_list_get(const VstaClassList *list,
                            size_t index,
                            VstaClassInfo *out);

/* Releases a class-list handle; null is a no-op. A non-null list is consumed and
 * must not be used or freed concurrently. A caught panic is recorded in this
 * thread's last error. Deallocation is not realtime-safe. */
void vsta_class_list_free(VstaClassList *list);

/* Loads one plugin from a UTF-8 path. format and sample_format use the named
 * constants above; class_id is null or points to exactly 16 readable bytes.
 * realtime != 0 configures realtime worker processing. The live host, inputs,
 * and exclusive out slot must remain valid during the call. On success out owns
 * a plugin released by vsta_plugin_free. Returns a status and sets per-thread
 * error details on failure. Startup allocates and waits, so this call is not
 * realtime-safe. */
int32_t vsta_host_load(const VstaHost *host,
                       const uint8_t *path,
                       size_t path_len,
                       int32_t format,
                       const uint8_t *class_id,
                       uint32_t sample_rate,
                       uint32_t block_size,
                       int32_t sample_format,
                       uint32_t timeout_ms,
                       VstaPlugin **out,
                       uint8_t realtime);

/* Releases a plugin handle; null is a no-op. A non-null plugin is consumed and
 * no other call may use it concurrently. A caught panic is recorded in this
 * thread's last error. Deallocation is not realtime-safe. */
void vsta_plugin_free(VstaPlugin *plugin);

/* Writes information about a live plugin. While the plugin owns its endpoint,
 * adopts the latest reported latency. After transferring the endpoint, use
 * vsta_blocks_info for current latency instead of this load-time snapshot.
 * out must be exclusively writable; the
 * plugin must not be freed or mutably accessed concurrently. Returns a status
 * and sets per-thread error details on failure. No realtime-safety guarantee is
 * made. */
int32_t vsta_plugin_info(const VstaPlugin *plugin, VstaPluginInfo *out);

/* Transfers the plugin's only block endpoint into a newly allocated owned
 * handle. plugin and out must be exclusively accessible. Release the returned
 * handle exactly once with vsta_blocks_free; the plugin remains separately
 * owned. Returns a status and sets per-thread error details on failure. This
 * call allocates and is not realtime-safe. */
int32_t vsta_plugin_take_blocks(VstaPlugin *plugin, VstaBlocks **out);

/* Adopts the latest reported latency, then writes the current geometry and
 * latency of a live block endpoint. Does not adopt a replacement worker or submit
 * audio. blocks may be used by only one thread at a time, and out must be
 * exclusive. Returns a
 * status and sets per-thread error details on failure. No realtime-safety
 * guarantee is made. */
int32_t vsta_blocks_info(VstaBlocks *blocks, VstaBlocksInfo *out);

/* Submits one f32 block without waiting. The live endpoint is exclusive to one
 * thread; input and output must provide the declared sample counts, be aligned,
 * and not overlap. Returns VSTA_BLOCK_DELIVERED, VSTA_BLOCK_MISSED, or
 * VSTA_BLOCK_INVALID_BUFFER. Normal results do not change last-error state; a
 * panic returns VSTA_PANIC and records it. This call is realtime-safe on normal
 * execution: it does not allocate, lock, or wait. */
int32_t vsta_blocks_process_f32(VstaBlocks *blocks,
                                const float *input,
                                size_t input_len,
                                float *output,
                                size_t output_len);

/* Submits one f64 block without waiting. Ownership, exclusivity, buffer, status,
 * per-thread error, and realtime-safety rules are the same as for
 * vsta_blocks_process_f32. */
int32_t vsta_blocks_process_f64(VstaBlocks *blocks,
                                const double *input,
                                size_t input_len,
                                double *output,
                                size_t output_len);

/* Releases a block endpoint; null is a no-op. A non-null endpoint is consumed,
 * must be used by only one thread, and must not race processing. A caught panic
 * is recorded in this thread's last error. Deallocation is not realtime-safe. */
void vsta_blocks_free(VstaBlocks *blocks);

/* Renders f32 samples through the plugin-owned endpoint. plugin must be live and
 * exclusive; input and output must provide their declared disjoint readable and
 * writable ranges. Returns a status and sets per-thread error details on failure.
 * The call allocates and may wait up to timeout_ms, so it is not realtime-safe. */
int32_t vsta_plugin_process_f32(VstaPlugin *plugin,
                                const float *input,
                                size_t input_len,
                                size_t frames,
                                size_t tail,
                                float *output,
                                size_t output_len,
                                uint32_t timeout_ms);

/* Renders f64 samples through the plugin-owned endpoint. Ownership, exclusivity,
 * buffer, timeout, failure, and realtime rules are the same as for
 * vsta_plugin_process_f32. */
int32_t vsta_plugin_process_f64(VstaPlugin *plugin,
                                const double *input,
                                size_t input_len,
                                size_t frames,
                                size_t tail,
                                double *output,
                                size_t output_len,
                                uint32_t timeout_ms);

/* Requests the plugin's parameters. plugin and out must be exclusive. On success
 * out owns a list released once with vsta_parameter_list_free. Returns a status
 * and sets per-thread error details on failure. The request allocates and waits,
 * so it is not realtime-safe. */
int32_t vsta_plugin_parameters(VstaPlugin *plugin,
                               uint32_t timeout_ms,
                               VstaParameterList **out);

/* Returns the number of entries in a live parameter list. The list must not be
 * freed concurrently. Failure returns 0 and sets this thread's last error and
 * kind, so zero can also be a valid length. No realtime-safety guarantee is
 * made. */
size_t vsta_parameter_list_len(const VstaParameterList *list);

/* Writes one parameter from a live list. Its name and unit are borrowed UTF-8
 * ranges valid only while the list remains live. out must be exclusive and the
 * list must not be freed during the call. Returns a status and sets per-thread
 * error details on failure. No realtime-safety guarantee is made. */
int32_t vsta_parameter_list_get(const VstaParameterList *list,
                                size_t index,
                                VstaParameter *out);

/* Releases a parameter-list handle; null is a no-op. A non-null list is consumed
 * and must not be used or freed concurrently. A caught panic is recorded in this
 * thread's last error. Deallocation is not realtime-safe. */
void vsta_parameter_list_free(VstaParameterList *list);

/* Sets a normalized parameter value on a live, exclusively accessible plugin.
 * When a parameter call returns successfully, a latency change the plug-in raised
 * during that call has been published. A change the plug-in makes later (from
 * its own thread, or when its processor consumes a queued VST3 parameter in a
 * process call) is reported when it happens and is adopted at the next block
 * boundary or the next vsta_blocks_info call.
 * Returns a status and sets per-thread error details on failure. The control
 * request waits up to timeout_ms and is not realtime-safe. */
int32_t vsta_plugin_set_parameter(VstaPlugin *plugin,
                                  uint32_t id,
                                  double value,
                                  uint32_t timeout_ms);

/* Saves opaque plugin state. plugin and out must be exclusive. On success out
 * owns bytes released once with vsta_bytes_free. Returns a status and sets
 * per-thread error details on failure. The request allocates and waits, so it is
 * not realtime-safe. */
int32_t vsta_plugin_save_state(VstaPlugin *plugin,
                               uint32_t timeout_ms,
                               VstaBytes **out);

/* Returns a borrowed pointer to a live bytes handle's data. The handle must stay
 * live and must not be freed concurrently while the pointer is used. Failure
 * returns null and sets this thread's last error and kind. No realtime-safety
 * guarantee is made. */
const uint8_t *vsta_bytes_data(const VstaBytes *bytes);

/* Returns the length of a live bytes handle. It must not be freed concurrently.
 * Failure returns 0 and sets this thread's last error and kind, so zero can also
 * be a valid length. No realtime-safety guarantee is made. */
size_t vsta_bytes_len(const VstaBytes *bytes);

/* Releases a bytes handle; null is a no-op. A non-null handle is consumed and
 * must not be used or freed concurrently. A caught panic is recorded in this
 * thread's last error. Deallocation is not realtime-safe. */
void vsta_bytes_free(VstaBytes *bytes);

/* Restores len opaque bytes into a live, exclusively accessible plugin. data
 * must remain readable for the call. When a state restore returns successfully,
 * the latency the plug-in reports for the restored state has been published, so
 * a following vsta_blocks_info returns it.
 * Returns a status and sets per-thread error
 * details on failure. The call allocates and waits up to timeout_ms, so it is
 * not realtime-safe. */
int32_t vsta_plugin_restore_state(VstaPlugin *plugin,
                                  const uint8_t *data,
                                  size_t len,
                                  uint32_t timeout_ms);

/* Opens the worker-owned editor for a live, exclusively accessible plugin.
 * Returns a status and sets per-thread error details on failure. The control
 * request waits up to timeout_ms and is not realtime-safe. */
int32_t vsta_plugin_open_editor(VstaPlugin *plugin, uint32_t timeout_ms);

/* Closes the worker-owned editor for a live, exclusively accessible plugin.
 * Returns a status and sets per-thread error details on failure. The control
 * request waits up to timeout_ms and is not realtime-safe. */
int32_t vsta_plugin_close_editor(VstaPlugin *plugin, uint32_t timeout_ms);

#ifdef __cplusplus
} /* extern "C" */
#endif

#endif /* VST_AUDIO_H */
