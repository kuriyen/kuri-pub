// Downloading a version's files to the device the page is open on, apart
// from how it is drawn: which versions offer it, fetching a file's blob over
// `get` and resuming where a stream stopped short (docs/contract.md, section
// 3), checking it against its manifest's size and digest, and handing it to
// the platform to save.

import 'package:crypto/crypto.dart' as crypto;
import 'package:flutter/foundation.dart';
import 'package:kuri_link/kuri_link.dart' show LinkError;

import 'depot.dart';
import 'front.dart' show size;

/// The most bytes one file may have to be downloaded to this device: the
/// page holds a file whole before it saves it. A larger one is delivered
/// to the share instead.
const maxDownloadBytes = 512 << 20;

/// How long to wait before asking again after a stream broke: the first
/// wait after a break, then the next if it breaks again without bringing a
/// byte. One break more than there are waits gives up.
const downloadBackoff = [
  Duration(milliseconds: 200),
  Duration(milliseconds: 600),
];

/// How many times in a row a stream may break without bringing a byte
/// before the download gives up: one more than [downloadBackoff] has waits,
/// so that every wait before giving up is in the table.
final downloadPatience = downloadBackoff.length + 1;

/// Whether `m` offers its files for download here: a version of an app
/// (kind `app`, or `app.` and a second segment, as `app.android`) that has
/// files.
bool offersDownload(Manifest m) =>
    (m.kind == 'app' || m.kind.startsWith('app.')) && m.files.isNotEmpty;

/// The name a file is saved under: the last segment of its path that is
/// not empty, or `download` for a path with none.
String fileName(String path) {
  final segments = path.split('/').where((s) => s.isNotEmpty);
  return segments.isEmpty ? 'download' : segments.last;
}

/// The media type a file is saved with, by the extension of the name it is
/// saved under ([fileName]). An Android package is named as one, so that a
/// phone offers to install it.
String mediaType(String path) {
  final name = fileName(path);
  final dot = name.lastIndexOf('.');
  final ext = dot < 0 ? '' : name.substring(dot + 1).toLowerCase();
  return switch (ext) {
    'apk' => 'application/vnd.android.package-archive',
    'zip' => 'application/zip',
    'json' => 'application/json',
    'txt' => 'text/plain',
    _ => 'application/octet-stream',
  };
}

/// A download that cannot finish: what is wrong with what came, for people.
class DownloadFault implements Exception {
  const DownloadFault(this.message);
  final String message;

  @override
  String toString() => message;
}

/// One file's bytes as they come, in order, into a buffer the size its
/// manifest lists, hashed as they arrive: one copy of the file, never more.
class Assembly {
  Assembly(this.file) : _bytes = Uint8List(file.size) {
    _hash = crypto.sha256.startChunkedConversion(_digest);
  }

  final FileEntry file;
  final Uint8List _bytes;
  final _digest = _Last();
  late final Sink<List<int>> _hash;
  int _got = 0;

  /// How many bytes came: where the next `get` starts.
  int get got => _got;
  bool get isWhole => _got == file.size;

  /// Adds the bytes that came next. More than the manifest lists is a fault.
  void add(Uint8List chunk) {
    if (chunk.length > file.size - _got) {
      throw DownloadFault(
        '${fileName(file.path)}: the depot sent more than the '
        '${file.size} bytes its manifest lists',
      );
    }
    _bytes.setRange(_got, _got + chunk.length, chunk);
    _got += chunk.length;
    _hash.add(chunk);
  }

  /// The whole file, once its digest is checked against the manifest's.
  Uint8List take() {
    if (!isWhole) {
      throw DownloadFault(
        '${fileName(file.path)}: only $_got of ${file.size} bytes came',
      );
    }
    if (file.digest.alg != 'sha256') {
      throw DownloadFault(
        '${fileName(file.path)}: its digest is ${file.digest.alg}, which '
        'this page cannot check',
      );
    }
    _hash.close();
    final hex = _digest.value.toString();
    if (hex != file.digest.hex) {
      throw DownloadFault(
        '${fileName(file.path)} does not match its digest: the manifest '
        'lists sha256:${file.digest.hex}, what came is sha256:$hex. '
        'Nothing was saved.',
      );
    }
    return _bytes;
  }
}

class _Last implements Sink<crypto.Digest> {
  late crypto.Digest value;

  @override
  void add(crypto.Digest data) => value = data;

  @override
  void close() {}
}

/// Fetches `file`'s blob from `depot` over `get`, checked against its size
/// and digest. A stream that ends or breaks short is asked again from
/// where it stopped; one that ends bringing nothing more says the depot's
/// file is whole and shorter than listed, which is a fault. A break is
/// asked again after a wait, [downloadBackoff], that `pause` spends.
/// `progress` is told the bytes that came so far.
Future<Uint8List> fetchFile(
  Depot depot,
  FileEntry file, {
  void Function(int got)? progress,
  Future<void> Function(Duration) pause = _sleep,
}) async {
  // What a manifest lists that this page cannot fetch or check is refused
  // before a byte is asked for.
  if (file.size < 0) {
    throw DownloadFault(
      '${fileName(file.path)}: its manifest lists a size of ${file.size} '
      'bytes, which no file has. Nothing was fetched.',
    );
  }
  if (file.digest.alg != 'sha256') {
    throw DownloadFault(
      '${fileName(file.path)}: its digest is ${file.digest.alg}, which '
      'this page cannot check. Nothing was fetched.',
    );
  }
  if (file.size > maxDownloadBytes) {
    throw DownloadFault(
      '${fileName(file.path)} is ${size(file.size)}; this page downloads '
      'files of up to ${size(maxDownloadBytes)}. Deliver it to the share '
      'instead.',
    );
  }
  final a = Assembly(file);
  var broken = 0;
  // The depot is asked at least once, an empty file too: what is saved is
  // always what this pairing was given.
  while (true) {
    final from = a.got;
    Object? broke;
    try {
      final s = await depot.openGet(file.digest, offset: from);
      try {
        while (true) {
          final part = await s.read(max: 1 << 20);
          if (part.isEmpty) break;
          a.add(part);
          progress?.call(a.got);
        }
      } finally {
        // A stream is a handle on a Rust object that only its `dispose`
        // frees at once, ending the stream at the depot too; otherwise it
        // stays open until the garbage collector finalizes the handle.
        s.dispose();
      }
    } on LinkError catch (e) {
      // A stream that broke, or no way through for now, is asked again;
      // a refusal (no `get` in this pairing, say) is not.
      if (e.fault != null) rethrow;
      broke = e;
    }
    if (broke == null && a.isWhole) break;
    if (a.got > from) {
      broken = 0;
    } else if (broke == null) {
      throw DownloadFault(
        '${fileName(file.path)}: the depot sent nothing after byte '
        '${a.got} of ${file.size}; its file is shorter than its manifest '
        'lists. Nothing was saved.',
      );
    } else if (++broken >= downloadPatience) {
      throw broke;
    }
    // A stream cut short is asked again at once; one that broke, after a
    // wait that grows while it keeps breaking before a byte.
    if (broke != null) {
      await pause(downloadBackoff[broken == 0 ? 0 : broken - 1]);
    }
  }
  return a.take();
}

Future<void> _sleep(Duration d) => Future<void>.delayed(d);

/// Where one file's download is.
class FileDownload {
  FileDownload(this.file);

  final FileEntry file;
  int got = 0;
  bool running = false;
  bool saved = false;
  String? error;
}

/// The downloads asked for on this page, by file. Each runs once at a
/// time; asking again after one failed or was saved starts it over.
class Downloads extends ChangeNotifier {
  Downloads({this.save = _noSave});

  /// Hands a file's bytes to the platform to save, under `name` as `type`.
  /// The page sets it; a test keeps what it is given.
  void Function(String name, Uint8List bytes, String type) save;

  static void _noSave(String name, Uint8List bytes, String type) =>
      throw UnsupportedError('saving files is for the web build, so far');

  final Map<(Digest, String), FileDownload> _all = {};

  static const _step = 256 << 10;

  FileDownload? of(FileEntry f) => _all[(f.digest, f.path)];

  /// Downloads `file` from `depot` and saves it; whether it was saved.
  /// Why not is the download's `error`.
  Future<bool> start(Depot depot, FileEntry file) async {
    final key = (file.digest, file.path);
    if (_all[key]?.running ?? false) return false;
    final d = _all[key] = FileDownload(file)..running = true;
    notifyListeners();
    try {
      final bytes = await fetchFile(
        depot,
        file,
        progress: (got) {
          // Told at most every [_step] bytes: a stream's chunks may be
          // small, and each telling redraws the file's row.
          if (got - d.got < _step && got < file.size) return;
          d.got = got;
          notifyListeners();
        },
      );
      save(fileName(file.path), bytes, mediaType(file.path));
      d.saved = true;
      return true;
    } catch (e) {
      d.error = '$e';
      return false;
    } finally {
      d.running = false;
      notifyListeners();
    }
  }
}
