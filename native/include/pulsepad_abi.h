/* Canonical C ABI Header for pulsepad_engine.dll (ABI v4)
 * Must match native/crates/pulsepad-ffi/src/lib.rs #[repr(C)] structs byte-for-byte.
 * PulsePadTouchC = 8 B, PulsePadSlotSnapshotC = 352 B, PulsePadEngineSnapshotC = 3048 B.
 */
#ifndef PULSEPAD_ABI_H
#define PULSEPAD_ABI_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define PULSEPAD_ABI_VERSION 4u
#define PULSEPAD_MAX_SLOTS 8u

typedef struct PulsePadEngineHandle PulsePadEngineHandle;

typedef struct PulsePadTouchC {
    uint8_t active;
    uint8_t tracking_id;
    uint16_t _pad;
    uint16_t x;
    uint16_t y;
} PulsePadTouchC;

typedef struct PulsePadSlotSnapshotC {
    uint64_t generation_id;
    uint8_t active;
    uint8_t model;
    uint8_t transport;
    uint8_t completeness;
    uint8_t battery_pct;
    uint8_t charging_state;
    uint8_t jack_flags;
    uint8_t competing_handle;
    uint8_t audio_streaming_live;
    uint8_t active_audio_dest;
    uint8_t trigger_status_l;
    uint8_t trigger_status_r;
    uint8_t axes[6];
    uint8_t bt_mac[6];
    uint32_t buttons;
    uint32_t sensor_timestamp;
    int16_t gyro_xyz[3];
    int16_t accel_xyz[3];
    float gyro_dps[3];
    float accel_g[3];
    PulsePadTouchC touches[2];
    uint32_t p50_write_us;
    uint32_t p95_write_us;
    uint32_t dropped_tx;
    uint32_t dropped_rx_crc;
    uint16_t rx_hz;
    uint8_t virtual_output_mode;
    uint8_t virtual_output_connected;
    float asrc_ppm;
    float haptic_rms_lr[2];
    float fft_bands[16];
    uint8_t hidhide_cloaked;
    uint8_t game_rumble_l;
    uint8_t game_rumble_r;
    uint8_t audio_error_code;
    uint8_t device_name_utf8[64];
    uint8_t competing_proc_utf8[32];
    uint8_t active_profile_id_utf8[32];
    uint8_t active_profile_name_utf8[32];
} PulsePadSlotSnapshotC;

typedef struct PulsePadEngineSnapshotC {
    uint32_t abi_version;
    uint32_t os_build;
    uint8_t process_loopback_supported;
    uint8_t emergency_stop_active;
    uint8_t dsu_running;
    uint8_t cuebus_running;
    uint32_t dsu_subscribers;
    uint32_t active_controller_count;
    uint8_t vigem_installed;
    uint8_t hidhide_installed;
    uint8_t hidhide_active;
    uint8_t hidhide_self_whitelisted;
    uint8_t auto_switch_enabled;
    uint8_t hidhide_busy;
    uint8_t hidhide_recovery_pending;
    uint8_t profiles_corrupt_recovered;
    uint32_t structural_seq;
    uint8_t last_bt_status_utf8[128];
    uint8_t foreground_exe_utf8[64];
    uint32_t audio_topology_seq;
    uint8_t bt_audio_active_count;
    uint8_t xinput_bus_used_count;
    uint8_t _hdr_pad[2];
    PulsePadSlotSnapshotC slots[PULSEPAD_MAX_SLOTS];
} PulsePadEngineSnapshotC;

#ifdef __cplusplus
static_assert(sizeof(PulsePadTouchC) == 8, "PulsePadTouchC ABI size mismatch");
static_assert(sizeof(PulsePadSlotSnapshotC) == 352, "PulsePadSlotSnapshotC ABI size mismatch");
static_assert(sizeof(PulsePadEngineSnapshotC) == 3048, "PulsePadEngineSnapshotC ABI size mismatch");
#elif defined(__STDC_VERSION__) && __STDC_VERSION__ >= 201112L
_Static_assert(sizeof(PulsePadTouchC) == 8, "PulsePadTouchC ABI size mismatch");
_Static_assert(sizeof(PulsePadSlotSnapshotC) == 352, "PulsePadSlotSnapshotC ABI size mismatch");
_Static_assert(sizeof(PulsePadEngineSnapshotC) == 3048, "PulsePadEngineSnapshotC ABI size mismatch");
#endif

uint32_t pulsepad_abi_version(void);
uint32_t pulsepad_snapshot_size(void);
uint32_t pulsepad_slot_size(void);
uint32_t pulsepad_last_error(uint8_t* out_utf8, uint32_t cap);

PulsePadEngineHandle* pulsepad_engine_create(void);
int32_t pulsepad_engine_destroy(PulsePadEngineHandle* engine);
int32_t pulsepad_engine_destroy_active(void);

int32_t pulsepad_poll_snapshot(
    PulsePadEngineHandle* engine,
    PulsePadEngineSnapshotC* out_buf,
    uint32_t out_bytes
);
int32_t pulsepad_emergency_stop(PulsePadEngineHandle* engine, uint8_t active);
int32_t pulsepad_emergency_stop_active(uint8_t active);
int32_t pulsepad_notify_device_change_active(void);

int32_t pulsepad_dispatch_json_cmd(
    PulsePadEngineHandle* engine,
    const uint8_t* json_utf8,
    uint32_t json_len
);
int32_t pulsepad_invoke_json(
    PulsePadEngineHandle* engine,
    const uint8_t* req_utf8,
    uint32_t req_len,
    uint8_t* out_utf8,
    uint32_t cap,
    uint32_t* out_len
);

#ifdef __cplusplus
}
#endif

#endif /* PULSEPAD_ABI_H */
