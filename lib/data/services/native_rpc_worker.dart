import 'dart:async';
import 'dart:convert';
import 'dart:ffi' as ffi;
import 'dart:isolate';
import 'dart:typed_data';

import 'package:ffi/ffi.dart';
import 'package:pulsepad_studio/data/ffi/pulsepad_abi.dart';

/// Result of a single persistent-worker `pulsepad_invoke_json` call.
class NativeRpcResult {
  const NativeRpcResult({
    required this.ok,
    this.jsonText,
    this.errorMessage = '',
  });

  final bool ok;
  final String? jsonText;
  final String errorMessage;
}

/// Persistent single-DLL-open background isolate executing `pulsepad_invoke_json` calls.
///
/// Key guarantees:
/// - Calls `DynamicLibrary.open(dllPath)` ONCE per isolate lifetime (zero per-call DLL handle leaks).
/// - Reads `pulsepad_last_error()` on the exact same OS thread whenever `rc != 0`.
/// - Uses exact two-call length-delimited sizing (`cap = outLen`, `Uint8List.fromList`, `utf8.decode`).
/// - Completes every pending `Completer` cleanly on `dispose()`.
class NativeRpcWorker {
  NativeRpcWorker({
    required this.dllPath,
    required this.handleAddress,
    required this.debugName,
  });

  final String dllPath;
  final int handleAddress;
  final String debugName;

  Isolate? _isolate;
  ReceivePort? _rxPort;
  SendPort? _txPort;
  Completer<SendPort?>? _readyCompleter;
  Future<void>? _startFuture;
  bool _disposed = false;
  int _nextId = 1;
  final Map<int, Completer<NativeRpcResult>> _pending = {};

  Future<void> _ensureStarted() {
    if (_disposed) {
      return Future.error(StateError('NativeRpcWorker "$debugName" disposed'));
    }
    return _startFuture ??= _spawn();
  }

  Future<void> _spawn() async {
    final ready = Completer<SendPort?>();
    _readyCompleter = ready;
    final rx = ReceivePort();
    _rxPort = rx;

    rx.listen((dynamic message) {
      if (message is SendPort && !ready.isCompleted) {
        ready.complete(message);
        return;
      }
      if (message is List && message.length == 4) {
        final id = message[0] as int;
        final ok = message[1] as bool;
        final text = message[2] as String?;
        final err = message[3] as String;
        final completer = _pending.remove(id);
        if (completer != null && !completer.isCompleted) {
          completer.complete(
            NativeRpcResult(ok: ok, jsonText: text, errorMessage: err),
          );
        }
      }
    });

    try {
      final spawned = await Isolate.spawn<List<Object>>(
        _workerMain,
        [rx.sendPort, dllPath, handleAddress],
        debugName: debugName,
      );
      if (_disposed) {
        spawned.kill(priority: Isolate.immediate);
        rx.close();
        _rxPort = null;
        return;
      }
      _isolate = spawned;
      final tx = await ready.future;
      if (_disposed || tx == null) {
        if (tx != null) {
          try {
            tx.send(null);
          } catch (_) {}
        }
        spawned.kill(priority: Isolate.immediate);
        _isolate = null;
        return;
      }
      _txPort = tx;
    } catch (e) {
      _rxPort?.close();
      _rxPort = null;
      _startFuture = null;
      rethrow;
    } finally {
      if (identical(_readyCompleter, ready)) {
        _readyCompleter = null;
      }
    }
  }

  Future<NativeRpcResult> invoke(String requestJson) async {
    if (_disposed) {
      return const NativeRpcResult(
        ok: false,
        errorMessage: 'Native RPC worker disposed',
      );
    }
    try {
      await _ensureStarted();
    } catch (e) {
      return NativeRpcResult(ok: false, errorMessage: e.toString());
    }
    if (_disposed || _txPort == null) {
      return const NativeRpcResult(
        ok: false,
        errorMessage: 'Native RPC worker unavailable',
      );
    }
    final id = _nextId++;
    final completer = Completer<NativeRpcResult>();
    _pending[id] = completer;
    _txPort!.send([id, requestJson]);
    return completer.future;
  }

  void dispose() {
    if (_disposed) return;
    _disposed = true;
    final ready = _readyCompleter;
    _readyCompleter = null;
    if (ready != null && !ready.isCompleted) {
      ready.complete(null);
    }
    try {
      _txPort?.send(null);
    } catch (_) {}
    _txPort = null;
    for (final c in _pending.values) {
      if (!c.isCompleted) {
        c.complete(
          const NativeRpcResult(
            ok: false,
            errorMessage: 'Engine shut down while request was pending',
          ),
        );
      }
    }
    _pending.clear();
    _rxPort?.close();
    _rxPort = null;
    _isolate?.kill(priority: Isolate.beforeNextEvent);
    _isolate = null;
  }

  static void _workerMain(List<Object> init) {
    final replyPort = init[0] as SendPort;
    final dllPath = init[1] as String;
    final handleAddr = init[2] as int;

    final dylib = ffi.DynamicLibrary.open(dllPath);
    final invoke = dylib
        .lookupFunction<PulsePadInvokeJsonNative, PulsePadInvokeJsonDart>(
          'pulsepad_invoke_json',
        );
    final lastError = dylib
        .lookupFunction<PulsePadLastErrorNative, PulsePadLastErrorDart>(
          'pulsepad_last_error',
        );
    final handle = ffi.Pointer<PulsePadEngineHandle>.fromAddress(handleAddr);

    final cmdPort = ReceivePort();
    replyPort.send(cmdPort.sendPort);

    const statusBufferTooSmall = -5;

    cmdPort.listen((dynamic message) {
      if (message == null) {
        cmdPort.close();
        return;
      }
      if (message is! List || message.length != 2) return;
      final id = message[0] as int;
      final reqJson = message[1] as String;
      final reqBytes = utf8.encode(reqJson);

      try {
        final result = using<NativeRpcResult>((arena) {
          final reqBuf = arena<ffi.Uint8>(reqBytes.length);
          reqBuf.asTypedList(reqBytes.length).setAll(0, reqBytes);
          final outLen = arena<ffi.Uint32>();
          outLen.value = 0;

          var cap = 65536;
          var outBuf = arena<ffi.Uint8>(cap);
          var rc = invoke(
            handle,
            reqBuf,
            reqBytes.length,
            outBuf,
            cap,
            outLen,
          );

          if (rc == statusBufferTooSmall && outLen.value > 0) {
            cap = outLen.value;
            outBuf = arena<ffi.Uint8>(cap);
            outLen.value = 0;
            rc = invoke(
              handle,
              reqBuf,
              reqBytes.length,
              outBuf,
              cap,
              outLen,
            );
          }

          if (rc != 0) {
            const errCap = 4096;
            final errBuf = arena<ffi.Uint8>(errCap);
            final errLen = lastError(errBuf, errCap);
            final errMsg = errLen > 0
                ? utf8.decode(
                    Uint8List.fromList(errBuf.asTypedList(errLen)),
                    allowMalformed: true,
                  )
                : 'Native RPC failed (code $rc)';
            return NativeRpcResult(ok: false, errorMessage: errMsg);
          }

          final len = outLen.value;
          if (len == 0) {
            return const NativeRpcResult(ok: true, jsonText: '');
          }
          final copy = Uint8List.fromList(outBuf.asTypedList(len));
          return NativeRpcResult(
            ok: true,
            jsonText: utf8.decode(copy, allowMalformed: true),
          );
        });
        replyPort.send([id, result.ok, result.jsonText, result.errorMessage]);
      } catch (e) {
        replyPort.send([id, false, null, e.toString()]);
      }
    });
  }
}
