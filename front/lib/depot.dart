// The depot as the front end sees it: the calls of app `pub` that browsing
// and delivering need (docs/contract.md, section 3), spoken in CBOR over Kuri
// Link.

import 'dart:typed_data';

import 'package:cbor/cbor.dart';
import 'package:kuri_link/kuri_link.dart';

/// Kuri Link's name for the depot's application (`kuri_pub::APP`).
const app = 'pub';

/// A blob or manifest's digest, `{alg, hex}`, read whatever its `alg`.
class Digest {
  const Digest(this.alg, this.hex);

  final String alg;
  final String hex;

  static Digest of(Object? v) {
    final m = v as Map;
    return Digest(m['alg'] as String, m['hex'] as String);
  }

  Map<String, String> toWire() => {'alg': alg, 'hex': hex};

  @override
  String toString() => '$alg:$hex';

  @override
  bool operator ==(Object other) =>
      other is Digest && other.alg == alg && other.hex == hex;

  @override
  int get hashCode => Object.hash(alg, hex);
}

/// The depot refused a call: `code` is one of the contract's fault codes
/// (section 4), `detail` is for people.
class DepotFault implements Exception {
  const DepotFault(this.code, this.detail);

  final String code;
  final String detail;

  /// A depot's fault message is always `<code>: <detail>`.
  static DepotFault parse(String message) {
    final at = message.indexOf(': ');
    return at < 0
        ? DepotFault(message, '')
        : DepotFault(message.substring(0, at), message.substring(at + 2));
  }

  @override
  String toString() => detail.isEmpty ? code : '$code: $detail';
}

class KindCount {
  const KindCount(this.kind, this.names);
  final String kind;
  final int names;
}

class NameEntry {
  const NameEntry(this.name, this.versions, this.channels);
  final String name;
  final int versions;

  /// Channel → the version it names.
  final Map<String, String> channels;
}

class VersionEntry {
  const VersionEntry(this.version, this.manifest, this.published);
  final String version;
  final Digest manifest;
  final DateTime published;
}

/// One page of a listing, and the cursor for the next one if there is more.
class Page<T> {
  const Page(this.items, this.next);
  final List<T> items;
  final String? next;
}

class FileEntry {
  const FileEntry(this.path, this.size);
  final String path;
  final int size;
}

class Dep {
  const Dep(this.kind, this.name, this.req);
  final String kind;
  final String name;
  final String req;
}

/// One version, read.
class Manifest {
  const Manifest({
    required this.kind,
    required this.name,
    required this.version,
    required this.digest,
    required this.files,
    required this.deps,
    required this.meta,
  });

  final String kind;
  final String name;
  final String version;
  final Digest digest;
  final List<FileEntry> files;
  final List<Dep> deps;
  final Map<String, String> meta;

  /// A manifest with no files and some deps names others: delivering it
  /// delivers each (section 2, `files`).
  bool get isList => files.isEmpty && deps.isNotEmpty;
}

enum Layout { tree, flat }

class Delivered {
  const Delivered({
    required this.kind,
    required this.name,
    required this.version,
    required this.dir,
    required this.files,
    required this.copied,
    required this.bytes,
  });

  final String kind;
  final String name;
  final String version;

  /// Where its paths went, relative to the share.
  final String dir;
  final int files;

  /// How many files this delivery wrote; the rest were already there.
  final int copied;
  final int bytes;
}

int _int(Object? v) => v is BigInt ? v.toInt() : v as int;

/// The depot, opened through Kuri Link.
class Depot {
  Depot(this.client);

  final LinkClient client;

  Future<Object?> _call(String method, Map<String, Object?> args) async {
    args.removeWhere((_, v) => v == null);
    final Uint8List reply;
    try {
      reply = await client.call(
        method: method,
        argsCbor: cbor.encode(CborValue(args)),
      );
    } on LinkError catch (e) {
      if (e.fault == FaultCode.app) throw DepotFault.parse(e.message);
      rethrow;
    }
    return cbor.decode(reply).toObject();
  }

  Future<List<KindCount>> kinds() async {
    final r = await _call('kinds', {}) as List;
    return [
      for (final k in r.cast<Map>())
        KindCount(k['kind'] as String, _int(k['names'])),
    ];
  }

  Future<Page<NameEntry>> list(String kind, {String? after}) async {
    final r = await _call('list', {'kind': kind, 'after': after}) as Map;
    return Page([
      for (final i in (r['items'] as List).cast<Map>())
        NameEntry(i['name'] as String, _int(i['versions']), {
          for (final MapEntry(:key, :value) in (i['channels'] as Map).entries)
            key as String: (value as Map)['version'] as String,
        }),
    ], r['next'] as String?);
  }

  Future<Page<VersionEntry>> versions(
    String kind,
    String name, {
    String? after,
  }) async {
    final r =
        await _call('versions', {'kind': kind, 'name': name, 'after': after})
            as Map;
    return Page([
      for (final i in (r['items'] as List).cast<Map>())
        VersionEntry(
          i['version'] as String,
          Digest.of(i['manifest']),
          DateTime.fromMillisecondsSinceEpoch(
            _int(i['published']),
            isUtc: true,
          ),
        ),
    ], r['next'] as String?);
  }

  Future<Manifest> manifest(String kind, String name, String version) async {
    final r =
        await _call('manifest', {
              'kind': kind,
              'name': name,
              'version': version,
            })
            as Map;
    final m = r['manifest'] as Map;
    return Manifest(
      kind: m['kind'] as String,
      name: m['name'] as String,
      version: m['version'] as String,
      digest: Digest.of(r['digest']),
      files: [
        for (final f in (m['files'] as List).cast<Map>())
          FileEntry(f['path'] as String, _int(f['size'])),
      ],
      deps: [
        for (final d in ((m['deps'] ?? const []) as List).cast<Map>())
          Dep(d['kind'] as String, d['name'] as String, d['req'] as String),
      ],
      meta: {
        for (final MapEntry(:key, :value)
            in ((m['meta'] ?? const {}) as Map).entries)
          key as String: value as String,
      },
    );
  }

  /// The version `channel` points at, and the channel's position; `null`
  /// if the channel does not exist yet.
  Future<({String version, int seq})?> onChannel(
    String kind,
    String name,
    String channel,
  ) async {
    try {
      final r =
          await _call('manifest', {
                'kind': kind,
                'name': name,
                'channel': channel,
              })
              as Map;
      return (version: r['version'] as String, seq: _int(r['seq']));
    } on DepotFault catch (f) {
      if (f.code == 'not_found') return null;
      rethrow;
    }
  }

  /// Moves `channel` to `version`, only if it is still at `expect` (0 for
  /// a channel that does not exist yet): `channel_moved` otherwise. Returns
  /// where it was and its new position.
  Future<({String? previous, int seq})> setChannel(
    String kind,
    String name,
    String channel,
    String version, {
    required int expect,
  }) async {
    final r =
        await _call('set_channel', {
              'kind': kind,
              'name': name,
              'channel': channel,
              'version': version,
              'expect': expect,
            })
            as Map;
    return (previous: r['previous'] as String?, seq: _int(r['seq']));
  }

  /// Copies the versions `manifests` name into the depot's share, and
  /// returns once every file is in place: for gigabytes, minutes.
  Future<List<Delivered>> deliver(List<Digest> manifests, Layout layout) async {
    final r =
        await _call('deliver', {
              'manifests': [for (final d in manifests) d.toWire()],
              'layout': layout.name,
            })
            as Map;
    return [
      for (final i in (r['items'] as List).cast<Map>())
        Delivered(
          kind: i['kind'] as String,
          name: i['name'] as String,
          version: i['version'] as String,
          dir: i['dir'] as String,
          files: _int(i['files']),
          copied: _int(i['copied']),
          bytes: _int(i['bytes']),
        ),
    ];
  }
}
