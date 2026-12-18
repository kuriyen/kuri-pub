// A LinkClient that answers each method with a reply the Rust contract crate
// encoded (test/golden/, written by crates/kuri-pub/tests/front_golden.rs),
// and keeps what it was asked.

import 'dart:async';
import 'dart:io';
import 'dart:typed_data';

import 'package:cbor/cbor.dart';
import 'package:kuri_link/kuri_link.dart';

Uint8List golden(String name) =>
    File('test/golden/$name.cbor').readAsBytesSync();

class Asked {
  Asked(this.method, this.args);
  final String method;
  final Object? args;
}

class FakeClient implements LinkClient {
  FakeClient(this.replies, {this.streams = const {}});

  /// Method → its reply's bytes, or a [LinkError] to throw.
  final Map<String, Object> replies;

  /// Method → the [FakeStream] `open` gives, or a [LinkError] to throw.
  final Map<String, Object> streams;
  final List<Asked> asked = [];

  /// When set, `open` answers only once it completes, as a builder does
  /// after fetching and unpacking a version's source.
  Future<void>? gate;

  @override
  Future<LinkStream> open({
    required String method,
    required List<int> argsCbor,
  }) async {
    asked.add(Asked(method, cbor.decode(argsCbor).toObject()));
    await gate;
    final stream = streams[method];
    if (stream is LinkError) throw stream;
    if (stream == null) throw StateError('no stream for $method');
    return stream as LinkStream;
  }

  @override
  Future<Uint8List> call({
    required String method,
    required List<int> argsCbor,
  }) async {
    asked.add(Asked(method, cbor.decode(argsCbor).toObject()));
    final reply = replies[method];
    if (reply is LinkError) throw reply;
    if (reply == null) throw StateError('no reply for $method');
    return reply as Uint8List;
  }

  @override
  dynamic noSuchMethod(Invocation invocation) =>
      throw UnimplementedError('${invocation.memberName}');
}

/// A stream whose back end sends `incoming`, `chunk` bytes at a time, then
/// ends its side; and keeps what it was sent.
class FakeStream implements LinkStream {
  FakeStream(
    this.incoming, {
    this.chunk = 1 << 20,
    this.holds = false,
    this.breaksOnFinish = false,
    this.breaksAfter,
  });

  /// Whether ending this side fails, as on a stream already broken.
  final bool breaksOnFinish;

  /// When set, reading fails as on a reset stream once this many bytes
  /// came.
  final int? breaksAfter;

  /// How many times its handle was freed: once, when it is done with.
  int disposed = 0;

  /// Whether, once `incoming` is read, the back end keeps its side open
  /// until this side is finished, as a builder does while it works.
  final bool holds;
  final _finishedHere = Completer<void>();

  final Uint8List incoming;
  final int chunk;
  int _at = 0;
  final List<Uint8List> written = [];
  int finished = 0;

  @override
  Future<Uint8List> read({required int max}) async {
    if (disposed > 0) throw StateError('read after dispose');
    if (breaksAfter case final at? when _at >= at) {
      throw const LinkError(message: 'the stream was reset');
    }
    if (holds && _at == incoming.length) {
      await _finishedHere.future;
      return Uint8List(0);
    }
    final n = [
      chunk,
      max,
      incoming.length - _at,
      if (breaksAfter case final at?) at - _at,
    ].reduce((a, b) => a < b ? a : b);
    final out = incoming.sublist(_at, _at + n);
    _at += n;
    return out;
  }

  @override
  Future<void> write({required List<int> data}) async {
    if (disposed > 0) throw StateError('write after dispose');
    written.add(Uint8List.fromList(data));
  }

  @override
  void dispose() => disposed++;

  @override
  bool get isDisposed => disposed > 0;

  @override
  Future<void> finish() async {
    finished++;
    if (breaksOnFinish) {
      throw const LinkError(message: 'the stream was reset');
    }
    if (!_finishedHere.isCompleted) _finishedHere.complete();
  }

  @override
  dynamic noSuchMethod(Invocation invocation) =>
      throw UnimplementedError('${invocation.memberName}');
}
