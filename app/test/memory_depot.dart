// A depot held in memory, answering app `pub`'s methods as the contract
// writes them (docs/contract.md, section 3), for the patch tab's tests: it
// keeps versions, channels and blobs, so a publish can be read back. The
// golden replies (fake_client.dart) fix the wire; this fixes behaviour.

import 'dart:typed_data';

import 'package:cbor/cbor.dart';
import 'package:crypto/crypto.dart' show sha256;
import 'package:kuri_link/kuri_link.dart';

class MemoryDepot implements LinkClient {
  /// kind → name → its versions' manifests, in publish order.
  final Map<String, Map<String, List<Map<String, Object?>>>> versions = {};

  /// kind → name → channel → (version, seq).
  final Map<String, Map<String, Map<String, (String, int)>>> channels = {};

  /// Blobs by their hex digest.
  final Map<String, Uint8List> blobs = {};

  /// Methods asked, in order.
  final List<String> asked = [];

  /// The versions `publish` recorded, as `kind/name@version`.
  final List<String> published = [];

  /// Methods refused as a gateway refuses a pairing that lacks them.
  Set<String> denied = {};

  /// Methods that fail once each, as a depot whose storage failed, then
  /// answer again.
  Set<String> failOnce = {};

  /// Fails each call it holds true for, as `failOnce` fails, given the
  /// method and its arguments.
  bool Function(String method, Map args)? failWhen;

  /// What each delivery placed, `kind/name/version`, in order.
  final List<String> delivered = [];

  /// The `offset` of each `get`, in order (0 where none was sent).
  final List<int> gets = [];

  /// When set, each `get` stream carries at most this many bytes, then
  /// ends as a whole one does: a stream cut short through a facade.
  int? getCutsAfter;

  /// When set, each `get` stream breaks after this many bytes: reading on
  /// fails with [getBreak].
  int? getBreaksAfter;

  /// How a `get` stream breaks: as a reset stream does, unless a test
  /// makes it a refusal.
  LinkError getBreak = const LinkError(message: 'the stream was reset');

  /// The `get` streams opened and not yet disposed.
  final Set<LinkStream> openGets = {};

  /// When set, each `put` stream breaks: writing and reading fail as on a
  /// reset stream.
  bool putBreaks = false;

  /// The `put` streams opened and not yet disposed.
  final Set<LinkStream> openPuts = {};

  static String hexOf(List<int> bytes) => sha256.convert(bytes).toString();

  static Map<String, String> digestOf(Map<String, Object?> manifest) => {
    'alg': 'sha256',
    'hex': hexOf(cbor.encode(CborValue(manifest))),
  };

  /// Publishes `manifest` as a publisher at home would, with its blobs.
  void add(
    Map<String, Object?> manifest, {
    Map<String, Uint8List> files = const {},
    String? channel,
  }) {
    for (final b in files.values) {
      blobs[hexOf(b)] = b;
    }
    final m = {
      'format': 1,
      'files': [
        for (final MapEntry(:key, :value) in files.entries)
          {
            'path': key,
            'digest': {'alg': 'sha256', 'hex': hexOf(value)},
            'size': value.length,
          },
      ],
      ...manifest,
    };
    _store(m);
    if (channel != null) {
      _move(
        m['kind'] as String,
        m['name'] as String,
        channel,
        m['version'] as String,
      );
    }
  }

  void _store(Map<String, Object?> m) =>
      ((versions[m['kind'] as String] ??= {})[m['name'] as String] ??= []).add(
        m,
      );

  (String?, int) _move(String kind, String name, String channel, String v) {
    final at = (channels[kind] ??= {})[name] ??= {};
    final before = at[channel];
    final seq = (before?.$2 ?? 0) + 1;
    at[channel] = (v, seq);
    return (before?.$1, seq);
  }

  Map<String, Object?>? _find(String kind, String name, String version) {
    for (final m in versions[kind]?[name] ?? const []) {
      if (m['version'] == version) return m;
    }
    return null;
  }

  Map<String, Object?>? _byDigest(Map digest) {
    for (final names in versions.values) {
      for (final list in names.values) {
        for (final m in list) {
          if (digestOf(m)['hex'] == digest['hex']) return m;
        }
      }
    }
    return null;
  }

  static Never _fault(String code, String detail) =>
      throw LinkError(fault: FaultCode.app, message: '$code: $detail');

  Object? _answer(String method, Map a) {
    switch (method) {
      case 'kinds':
        return [
          for (final k in versions.keys.toList()..sort())
            {'kind': k, 'names': versions[k]!.length},
        ];
      case 'list':
        final names = versions[a['kind']] ?? const {};
        return {
          'items': [
            for (final n in names.keys.toList()..sort())
              {
                'name': n,
                'versions': names[n]!.length,
                'channels': {
                  for (final MapEntry(:key, :value)
                      in (channels[a['kind']]?[n] ?? const {}).entries)
                    key: {'version': value.$1, 'seq': value.$2},
                },
              },
          ],
        };
      case 'versions':
        final list = versions[a['kind']]?[a['name']];
        if (list == null) _fault('not_found', '${a['name']}');
        return {
          'items': [
            for (final (i, m) in list.indexed)
              {
                'version': m['version'],
                'manifest': digestOf(m),
                'published': 1796860800000 + i * 60000,
              },
          ],
        };
      case 'manifest':
        final kind = a['kind'] as String, name = a['name'] as String;
        final channel = a['channel'] as String?;
        final on = channel == null ? null : channels[kind]?[name]?[channel];
        if (channel != null && on == null) _fault('not_found', channel);
        final m = _find(kind, name, on?.$1 ?? a['version'] as String);
        if (m == null) _fault('not_found', name);
        return {
          'version': m['version'],
          'digest': digestOf(m),
          'manifest': m,
          if (on != null) 'seq': on.$2,
        };
      case 'has':
        return [
          for (final d in (a['digests'] as List).cast<Map>())
            blobs.containsKey(d['hex']),
        ];
      case 'publish':
        final m = (a['manifest'] as Map).cast<String, Object?>();
        if (m['files'] is! List) _fault('bad_manifest', 'no files');
        for (final f in (m['files'] as List).cast<Map>()) {
          final b = blobs[(f['digest'] as Map)['hex']];
          if (b == null || b.length != f['size']) {
            _fault('missing_blobs', '${f['path']}');
          }
        }
        final had = _find(
          m['kind'] as String,
          m['name'] as String,
          m['version'] as String,
        );
        if (had != null) {
          if (digestOf(had)['hex'] == digestOf(m)['hex']) {
            return {'digest': digestOf(had), 'created': false};
          }
          _fault('conflict', 'stored sha256:${digestOf(had)['hex']}');
        }
        _store(m);
        published.add('${m['kind']}/${m['name']}@${m['version']}');
        return {'digest': digestOf(m), 'created': true};
      case 'set_channel':
        final kind = a['kind'] as String, name = a['name'] as String;
        final channel = a['channel'] as String;
        final now = channels[kind]?[name]?[channel];
        if (a['expect'] != null && (now?.$2 ?? 0) != a['expect']) {
          _fault('channel_moved', channel);
        }
        final (previous, seq) = _move(
          kind,
          name,
          channel,
          a['version'] as String,
        );
        return {'previous': previous, 'seq': seq};
      case 'deliver':
        // A list delivers its members in its place, each once (section 3).
        final out = <Map<String, Object?>>[];
        final seen = <String>{};
        void reach(Map<String, Object?> m) {
          final d = digestOf(m);
          if (!seen.add(d['hex']!)) return;
          final files = m['files'] as List;
          final deps = (m['deps'] ?? const []) as List;
          if (files.isEmpty && deps.isNotEmpty) {
            for (final dep in deps.cast<Map>()) {
              final member = _find(
                dep['kind'] as String,
                dep['name'] as String,
                dep['req'] as String,
              );
              if (member == null) _fault('not_found', '${dep['name']}');
              reach(member);
            }
            return;
          }
          delivered.add('${m['kind']}/${m['name']}/${m['version']}');
          out.add({
            'kind': m['kind'],
            'name': m['name'],
            'version': m['version'],
            'manifest': d,
            'dir': a['layout'] == 'flat'
                ? '${m['kind']}'
                : '${m['kind']}/${m['name']}/${m['version']}',
            'files': files.length,
            'copied': files.length,
            'bytes': 0,
          });
        }

        for (final d in (a['manifests'] as List).cast<Map>()) {
          reach(_byDigest(d) ?? _fault('not_found', '${d['hex']}'));
        }
        return {'items': out};
    }
    throw LinkError(fault: FaultCode.methodNotFound, message: method);
  }

  @override
  Future<Uint8List> call({
    required String method,
    required List<int> argsCbor,
  }) async {
    asked.add(method);
    if (denied.contains(method)) {
      throw LinkError(fault: FaultCode.denied, message: 'not granted');
    }
    if (failOnce.remove(method)) _fault('storage', 'the disk is full');
    final args = cbor.decode(argsCbor).toObject() as Map;
    if (failWhen?.call(method, args) ?? false) {
      _fault('storage', 'the disk is full');
    }
    return Uint8List.fromList(cbor.encode(CborValue(_answer(method, args))));
  }

  @override
  Future<LinkStream> open({
    required String method,
    required List<int> argsCbor,
  }) async {
    asked.add(method);
    if (denied.contains(method)) {
      throw LinkError(fault: FaultCode.denied, message: 'not granted');
    }
    final a = cbor.decode(argsCbor).toObject() as Map;
    switch (method) {
      case 'put':
        return _Put(
          this,
          (a['digest'] as Map)['hex'] as String,
          a['size'] as int,
        );
      case 'get':
        final hex = (a['digest'] as Map)['hex'] as String;
        final offset = (a['offset'] ?? 0) as int;
        gets.add(offset);
        final blob = blobs[hex] ?? _fault('not_found', hex);
        if (offset > blob.length) _fault('bad_range', '$offset');
        return _Get(
          this,
          Uint8List.sublistView(blob, offset),
          cutAfter: getCutsAfter,
          breakAfter: getBreaksAfter,
        );
    }
    throw LinkError(fault: FaultCode.methodNotFound, message: method);
  }

  @override
  dynamic noSuchMethod(Invocation invocation) =>
      throw UnimplementedError('${invocation.memberName}');
}

/// A `put`: takes the bytes, checks them at end-of-stream, answers once.
/// The depot counts it open until it is disposed.
class _Put implements LinkStream {
  _Put(this.depot, this.hex, this.size) {
    depot.openPuts.add(this);
  }

  static const _reset = LinkError(message: 'the stream was reset');

  final MemoryDepot depot;
  final String hex;
  final int size;
  final _bytes = BytesBuilder();
  Uint8List? _reply;

  @override
  Future<void> write({required List<int> data}) async {
    if (depot.putBreaks) throw _reset;
    _bytes.add(data);
  }

  @override
  Future<void> finish() async {
    final b = _bytes.takeBytes();
    final Object result;
    if (b.length != size) {
      result = {
        'error': {'code': 'size_mismatch', 'detail': '${b.length}'},
      };
    } else if (MemoryDepot.hexOf(b) != hex) {
      result = {
        'error': {'code': 'digest_mismatch', 'detail': hex},
      };
    } else {
      result = {'stored': !depot.blobs.containsKey(hex)};
      depot.blobs[hex] = b;
    }
    _reply = Uint8List.fromList(cbor.encode(CborValue(result)));
  }

  @override
  Future<Uint8List> read({required int max}) async {
    if (depot.putBreaks) throw _reset;
    final r = _reply;
    if (r == null) throw StateError('read before finish');
    _reply = Uint8List(0);
    return r;
  }

  @override
  void dispose() {
    if (!depot.openPuts.remove(this)) throw StateError('disposed twice');
  }

  @override
  bool get isDisposed => !depot.openPuts.contains(this);

  @override
  dynamic noSuchMethod(Invocation invocation) =>
      throw UnimplementedError('${invocation.memberName}');
}

/// A `get`: the blob's bytes from the offset asked, in chunks of 64 KiB,
/// then end-of-stream; cut short or broken where the depot says. The depot
/// counts it open until it is disposed.
class _Get implements LinkStream {
  _Get(this.depot, this.bytes, {this.cutAfter, this.breakAfter}) {
    depot.openGets.add(this);
  }

  final MemoryDepot depot;
  final Uint8List bytes;
  final int? cutAfter;
  final int? breakAfter;
  int _at = 0;

  @override
  Future<Uint8List> read({required int max}) async {
    final broken = breakAfter;
    if (broken != null && _at >= broken) {
      throw depot.getBreak;
    }
    final end = [
      bytes.length,
      _at + (max < 1 << 16 ? max : 1 << 16),
      ?cutAfter,
      ?breakAfter,
    ].reduce((a, b) => a < b ? a : b);
    final out = Uint8List.fromList(Uint8List.sublistView(bytes, _at, end));
    _at = end;
    return out;
  }

  @override
  Future<void> finish() async {}

  @override
  void dispose() {
    if (!depot.openGets.remove(this)) throw StateError('disposed twice');
  }

  @override
  bool get isDisposed => !depot.openGets.contains(this);

  @override
  dynamic noSuchMethod(Invocation invocation) =>
      throw UnimplementedError('${invocation.memberName}');
}
