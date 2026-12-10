import 'dart:ffi' as ffi;

/// Canonical ABI version mirrored from `native/include/pulsepad_abi.h` (ABI v4).
/// Exact sizes enforced at startup:
/// - `PulsePadTouchC` = 8 B
/// - `PulsePadSlotSnapshotC` = 352 B
/// - `PulsePadEngineSnapshotC` = 3048 B (8 controller slots)
const int kPulsePadAbiVersion = 4;
const int kPulsePadMaxSlots = 8;

final class PulsePadEngineHandle extends ffi.Opaque {}

final class PulsePadTouchC extends ffi.Struct {
  @ffi.Uint8()
  external int active;

  @ffi.Uint8()
  external int trackingId;

  @ffi.Uint16()
  external int pad;

  @ffi.Uint16()
  external int x;

  @ffi.Uint16()
  external int y;
}

final class PulsePadSlotSnapshotC extends ffi.Struct {
  @ffi.Uint64()
  external int generationId;

  @ffi.Uint8()
  external int active;

  @ffi.Uint8()
  external int model;

  @ffi.Uint8()
  external int transport;

  @ffi.Uint8()
  external int completeness;

  @ffi.Uint8()
  external int batteryPct;

  @ffi.Uint8()
  external int chargingState;

  @ffi.Uint8()
  external int jackFlags;

  @ffi.Uint8()
  external int competingHandle;

  @ffi.Uint8()
  external int audioStreamingLive;

  @ffi.Uint8()
  external int activeAudioDest;

  @ffi.Uint8()
  external int triggerStatusL;

  @ffi.Uint8()
  external int triggerStatusR;

  @ffi.Array<ffi.Uint8>(6)
  external ffi.Array<ffi.Uint8> axes;

  @ffi.Array<ffi.Uint8>(6)
  external ffi.Array<ffi.Uint8> btMac;

  @ffi.Uint32()
  external int buttons;

  @ffi.Uint32()
  external int sensorTimestamp;

  @ffi.Array<ffi.Int16>(3)
  external ffi.Array<ffi.Int16> gyroXyz;

  @ffi.Array<ffi.Int16>(3)
  external ffi.Array<ffi.Int16> accelXyz;

  @ffi.Array<ffi.Float>(3)
  external ffi.Array<ffi.Float> gyroDps;

  @ffi.Array<ffi.Float>(3)
  external ffi.Array<ffi.Float> accelG;

  @ffi.Array<PulsePadTouchC>(2)
  external ffi.Array<PulsePadTouchC> touches;

  @ffi.Uint32()
  external int p50WriteUs;

  @ffi.Uint32()
  external int p95WriteUs;

  @ffi.Uint32()
  external int droppedTx;

  @ffi.Uint32()
  external int droppedRxCrc;

  @ffi.Uint16()
  external int rxHz;

  @ffi.Uint8()
  external int virtualOutputMode;

  @ffi.Uint8()
  external int virtualOutputConnected;

  @ffi.Float()
  external double asrcPpm;

  @ffi.Array<ffi.Float>(2)
  external ffi.Array<ffi.Float> hapticRmsLr;

  @ffi.Array<ffi.Float>(16)
  external ffi.Array<ffi.Float> fftBands;

  @ffi.Uint8()
  external int hidhideCloaked;

  @ffi.Uint8()
  external int gameRumbleL;

  @ffi.Uint8()
  external int gameRumbleR;

  @ffi.Uint8()
  external int audioErrorCode;

  @ffi.Array<ffi.Uint8>(64)
  external ffi.Array<ffi.Uint8> deviceNameUtf8;

  @ffi.Array<ffi.Uint8>(32)
  external ffi.Array<ffi.Uint8> competingProcUtf8;

  @ffi.Array<ffi.Uint8>(32)
  external ffi.Array<ffi.Uint8> activeProfileIdUtf8;

  @ffi.Array<ffi.Uint8>(32)
  external ffi.Array<ffi.Uint8> activeProfileNameUtf8;
}

final class PulsePadEngineSnapshotC extends ffi.Struct {
  @ffi.Uint32()
  external int abiVersion;

  @ffi.Uint32()
  external int osBuild;

  @ffi.Uint8()
  external int processLoopbackSupported;

  @ffi.Uint8()
  external int emergencyStopActive;

  @ffi.Uint8()
  external int dsuRunning;

  @ffi.Uint8()
  external int cuebusRunning;

  @ffi.Uint32()
  external int dsuSubscribers;

  @ffi.Uint32()
  external int activeControllerCount;

  @ffi.Uint8()
  external int vigemInstalled;

  @ffi.Uint8()
  external int hidhideInstalled;

  @ffi.Uint8()
  external int hidhideActive;

  @ffi.Uint8()
  external int hidhideSelfWhitelisted;

  @ffi.Uint8()
  external int autoSwitchEnabled;

  @ffi.Uint8()
  external int hidhideBusy;

  @ffi.Uint8()
  external int hidhideRecoveryPending;

  @ffi.Uint8()
  external int profilesCorruptRecovered;

  @ffi.Uint32()
  external int structuralSeq;

  @ffi.Array<ffi.Uint8>(128)
  external ffi.Array<ffi.Uint8> lastBtStatusUtf8;

  @ffi.Array<ffi.Uint8>(64)
  external ffi.Array<ffi.Uint8> foregroundExeUtf8;

  @ffi.Uint32()
  external int audioTopologySeq;

  @ffi.Uint8()
  external int btAudioActiveCount;

  @ffi.Uint8()
  external int xinputBusUsedCount;

  @ffi.Array<ffi.Uint8>(2)
  external ffi.Array<ffi.Uint8> hdrPad;

  @ffi.Array<PulsePadSlotSnapshotC>(kPulsePadMaxSlots)
  external ffi.Array<PulsePadSlotSnapshotC> slots;
}

typedef PulsePadAbiVersionNative = ffi.Uint32 Function();
typedef PulsePadAbiVersionDart = int Function();

typedef PulsePadLastErrorNative =
    ffi.Uint32 Function(ffi.Pointer<ffi.Uint8>, ffi.Uint32);
typedef PulsePadLastErrorDart = int Function(ffi.Pointer<ffi.Uint8>, int);

typedef PulsePadCreateNative = ffi.Pointer<PulsePadEngineHandle> Function();
typedef PulsePadCreateDart = ffi.Pointer<PulsePadEngineHandle> Function();

typedef PulsePadDestroyNative =
    ffi.Int32 Function(ffi.Pointer<PulsePadEngineHandle>);
typedef PulsePadDestroyDart = int Function(ffi.Pointer<PulsePadEngineHandle>);

typedef PulsePadPollSnapshotNative =
    ffi.Int32 Function(
      ffi.Pointer<PulsePadEngineHandle>,
      ffi.Pointer<PulsePadEngineSnapshotC>,
      ffi.Uint32,
    );
typedef PulsePadPollSnapshotDart =
    int Function(
      ffi.Pointer<PulsePadEngineHandle>,
      ffi.Pointer<PulsePadEngineSnapshotC>,
      int,
    );

typedef PulsePadEmergencyStopNative =
    ffi.Int32 Function(ffi.Pointer<PulsePadEngineHandle>, ffi.Uint8);
typedef PulsePadEmergencyStopDart =
    int Function(ffi.Pointer<PulsePadEngineHandle>, int);

typedef PulsePadDispatchJsonNative =
    ffi.Int32 Function(
      ffi.Pointer<PulsePadEngineHandle>,
      ffi.Pointer<ffi.Uint8>,
      ffi.Uint32,
    );
typedef PulsePadDispatchJsonDart =
    int Function(
      ffi.Pointer<PulsePadEngineHandle>,
      ffi.Pointer<ffi.Uint8>,
      int,
    );

typedef PulsePadInvokeJsonNative =
    ffi.Int32 Function(
      ffi.Pointer<PulsePadEngineHandle>,
      ffi.Pointer<ffi.Uint8>,
      ffi.Uint32,
      ffi.Pointer<ffi.Uint8>,
      ffi.Uint32,
      ffi.Pointer<ffi.Uint32>,
    );
typedef PulsePadInvokeJsonDart =
    int Function(
      ffi.Pointer<PulsePadEngineHandle>,
      ffi.Pointer<ffi.Uint8>,
      int,
      ffi.Pointer<ffi.Uint8>,
      int,
      ffi.Pointer<ffi.Uint32>,
    );

/// Bound native symbols for `pulsepad_engine.dll` (ABI v4).
class PulsePadNativeBindings {
  PulsePadNativeBindings(ffi.DynamicLibrary dylib)
    : abiVersion = dylib
          .lookupFunction<PulsePadAbiVersionNative, PulsePadAbiVersionDart>(
            'pulsepad_abi_version',
          ),
      snapshotSize = dylib
          .lookupFunction<PulsePadAbiVersionNative, PulsePadAbiVersionDart>(
            'pulsepad_snapshot_size',
          ),
      slotSize = dylib
          .lookupFunction<PulsePadAbiVersionNative, PulsePadAbiVersionDart>(
            'pulsepad_slot_size',
          ),
      lastError = dylib
          .lookupFunction<PulsePadLastErrorNative, PulsePadLastErrorDart>(
            'pulsepad_last_error',
          ),
      engineCreate = dylib
          .lookupFunction<PulsePadCreateNative, PulsePadCreateDart>(
            'pulsepad_engine_create',
          ),
      engineDestroy = dylib
          .lookupFunction<PulsePadDestroyNative, PulsePadDestroyDart>(
            'pulsepad_engine_destroy',
          ),
      pollSnapshot = dylib
          .lookupFunction<PulsePadPollSnapshotNative, PulsePadPollSnapshotDart>(
            'pulsepad_poll_snapshot',
          ),
      emergencyStop = dylib
          .lookupFunction<
            PulsePadEmergencyStopNative,
            PulsePadEmergencyStopDart
          >('pulsepad_emergency_stop'),
      dispatchJsonCmd = dylib
          .lookupFunction<PulsePadDispatchJsonNative, PulsePadDispatchJsonDart>(
            'pulsepad_dispatch_json_cmd',
          ),
      invokeJson = dylib
          .lookupFunction<PulsePadInvokeJsonNative, PulsePadInvokeJsonDart>(
            'pulsepad_invoke_json',
          );

  final PulsePadAbiVersionDart abiVersion;
  final PulsePadAbiVersionDart snapshotSize;
  final PulsePadAbiVersionDart slotSize;
  final PulsePadLastErrorDart lastError;
  final PulsePadCreateDart engineCreate;
  final PulsePadDestroyDart engineDestroy;
  final PulsePadPollSnapshotDart pollSnapshot;
  final PulsePadEmergencyStopDart emergencyStop;
  final PulsePadDispatchJsonDart dispatchJsonCmd;
  final PulsePadInvokeJsonDart invokeJson;
}
