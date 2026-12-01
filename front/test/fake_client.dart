// A LinkClient that answers each method with a reply the Rust contract crate
// encoded (test/golden/, written by crates/kuri-pub/tests/front_golden.rs),
// and keeps what it was asked.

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
  FakeClient(this.replies);

  /// Method → its reply's bytes, or a [LinkError] to throw.
  final Map<String, Object> replies;
  final List<Asked> asked = [];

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
