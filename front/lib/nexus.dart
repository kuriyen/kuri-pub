// Nexus Mods, as the patch tab reads it: a mod's name, picture and files,
// through Nexus's public API, with the person's own API key.
//
// The key is the person's, typed into this page and kept in this browser
// only. It goes to api.nexusmods.com, in the `apikey` header Nexus asks for,
// and nowhere else: not to the depot, not into a manifest, not to a log.
// A free account's key reads a mod and its files; downloading a file stays
// a click on Nexus's own page, so the page only opens that page.

import 'dart:convert';

import 'package:shared_preferences/shared_preferences.dart';

/// Where the API is; the key goes to this host only.
const nexusApi = 'api.nexusmods.com';

/// A GET's answer: its status and its body as text.
class Fetched {
  const Fetched(this.status, this.body);
  final int status;
  final String body;
}

/// Fetches `url` with `headers`, sending no cookie and no referrer. The page
/// supplies it; a test answers it.
typedef Fetch = Future<Fetched> Function(Uri url, Map<String, String> headers);

/// Nexus refused or failed a request. `status` is HTTP's, 0 for none.
class NexusError implements Exception {
  const NexusError(this.status, this.message);
  final int status;
  final String message;

  @override
  String toString() => message;
}

/// Where a version on the depot came from on Nexus, from its manifest's
/// meta: `nexus.game` (Nexus's name for the game, as in its addresses),
/// `nexus.mod`, and `nexus.file`, the file the version was made from, when
/// it is known. Null where the meta names no Nexus mod, or names one in a
/// shape Nexus's addresses cannot hold.
class NexusRef {
  const NexusRef(this.game, this.mod, this.file);

  final String game;
  final int mod;
  final int? file;

  static final _game = RegExp(r'^[a-z0-9]{1,64}$');
  static final _id = RegExp(r'^[0-9]{1,12}$');

  static NexusRef? of(Map<String, String> meta) {
    final game = meta['nexus.game'], mod = meta['nexus.mod'];
    if (game == null || mod == null) return null;
    if (!_game.hasMatch(game) || !_id.hasMatch(mod)) return null;
    final file = meta['nexus.file'];
    return NexusRef(
      game,
      int.parse(mod),
      file != null && _id.hasMatch(file) ? int.parse(file) : null,
    );
  }

  /// The mod's page on Nexus.
  Uri get page => Uri.https('www.nexusmods.com', '/$game/mods/$mod');

  /// The mod's files tab, on `file` if one is given: where a person without
  /// Premium downloads it.
  Uri files({int? file}) => Uri.https('www.nexusmods.com', '/$game/mods/$mod', {
    'tab': 'files',
    if (file != null) 'file_id': '$file',
  });
}

/// A mod, as Nexus describes it.
class NexusMod {
  const NexusMod({
    required this.name,
    required this.summary,
    required this.version,
    required this.author,
    this.picture,
  });

  final String name;
  final String summary;

  /// The version the mod's page names: text its author writes, not a file.
  final String version;
  final String author;

  /// Its main picture, on Nexus's image host; null where it has none or
  /// names one that is not https.
  final Uri? picture;

  static NexusMod parse(Map<String, dynamic> j) {
    final p = j['picture_url'];
    final picture = p is String ? Uri.tryParse(p) : null;
    return NexusMod(
      name: (j['name'] ?? '') as String,
      summary: (j['summary'] ?? '') as String,
      version: (j['version'] ?? '') as String,
      author: (j['author'] ?? '') as String,
      picture: picture != null && picture.scheme == 'https' ? picture : null,
    );
  }
}

/// One file of a mod on Nexus.
class NexusFile {
  const NexusFile({
    required this.id,
    required this.name,
    required this.version,
    required this.category,
    required this.uploaded,
    required this.fileName,
    required this.sizeKb,
  });

  final int id;
  final String name;
  final String version;

  /// `MAIN`, `UPDATE`, `OPTIONAL`, `OLD_VERSION`, `MISCELLANEOUS`,
  /// `ARCHIVED`, as Nexus writes them.
  final String category;
  final DateTime uploaded;
  final String fileName;
  final int sizeKb;

  static NexusFile parse(Map<String, dynamic> j) => NexusFile(
    id: (j['file_id'] as num).toInt(),
    name: (j['name'] ?? '') as String,
    version: ((j['version'] ?? j['mod_version'] ?? '') as String).trim(),
    category: (j['category_name'] ?? '') as String,
    uploaded: DateTime.fromMillisecondsSinceEpoch(
      ((j['uploaded_timestamp'] ?? 0) as num).toInt() * 1000,
      isUtc: true,
    ),
    fileName: (j['file_name'] ?? '') as String,
    sizeKb: ((j['size_kb'] ?? 0) as num).toInt(),
  );

  /// Whether this is a file a person installs the mod from, rather than an
  /// old one, an extra, or a patch over another file.
  bool get isMain => category == 'MAIN';
}

/// The person's own account, as its key shows it.
class NexusUser {
  const NexusUser(this.name, this.premium);
  final String name;
  final bool premium;
}

/// Nexus's API, with the person's key.
class Nexus {
  Nexus(this.fetch, this.key);

  final Fetch fetch;
  final String key;

  final _mods = <(String, int), Future<NexusMod>>{};

  Future<Object?> _get(String path) async {
    final url = Uri.https(nexusApi, path);
    final Fetched r;
    try {
      r = await fetch(url, {'apikey': key, 'accept': 'application/json'});
    } catch (e) {
      throw NexusError(0, 'Nexus could not be reached: $e');
    }
    if (r.status == 401) {
      throw const NexusError(401, 'Nexus refused the API key');
    }
    if (r.status == 429) {
      throw const NexusError(429, 'Nexus\'s limit for this key is reached');
    }
    if (r.status == 404) throw const NexusError(404, 'Not on Nexus');
    if (r.status != 200) {
      throw NexusError(r.status, 'Nexus answered ${r.status}');
    }
    try {
      return jsonDecode(r.body);
    } on FormatException {
      throw const NexusError(0, 'Nexus\'s answer is not JSON');
    }
  }

  /// Reads an answer with `read`; an answer of another shape than the one
  /// read is Nexus's fault, said as such, not a crash of the page.
  Future<T> _read<T>(String path, T Function(Map<String, dynamic>) read) async {
    final j = await _get(path);
    try {
      return read(j as Map<String, dynamic>);
    } on TypeError {
      throw const NexusError(0, 'Nexus\'s answer is not in the shape expected');
    }
  }

  Future<NexusUser> validate() => _read(
    '/v1/users/validate.json',
    (j) => NexusUser((j['name'] ?? '') as String, j['is_premium'] == true),
  );

  /// A mod, asked once per page load and game.
  Future<NexusMod> mod(String game, int id) => _mods[(game, id)] ??=
      _read('/v1/games/$game/mods/$id.json', NexusMod.parse).catchError((
        Object e,
      ) {
        _mods.remove((game, id));
        throw e;
      });

  Future<List<NexusFile>> files(String game, int id) => _read(
    '/v1/games/$game/mods/$id/files.json',
    (j) => [
      for (final f in (j['files'] as List? ?? const []).cast<Map>())
        NexusFile.parse(f.cast<String, dynamic>()),
    ],
  );
}

/// What a check against Nexus found.
enum UpdateState {
  /// Nothing newer than the version on the depot.
  current,

  /// A newer main file, by file id: certain.
  update,

  /// The version texts differ, but no file id says which is newer.
  maybe,
}

class UpdateCheck {
  const UpdateCheck(this.state, this.newer, this.note);

  final UpdateState state;

  /// Main files newer than the depot's, newest first; for [UpdateState.maybe],
  /// every main file.
  final List<NexusFile> newer;

  /// How it was decided, for the person.
  final String note;
}

/// Compares the depot's version with Nexus's files. By file id where the
/// version records the file it was made from (`nexus.file`): Nexus's ids
/// only grow, so a main file with a greater id is newer. Without it, only
/// the version texts can be compared, which says that they differ, not
/// which is newer: the answer is then uncertain.
UpdateCheck checkUpdate({
  required NexusRef ref,
  required String depotVersion,
  required NexusMod mod,
  required List<NexusFile> files,
}) {
  final main = files.where((f) => f.isMain).toList()
    ..sort((a, b) => b.id.compareTo(a.id));
  final base = ref.file;
  if (base != null) {
    final newer = [
      for (final f in main)
        if (f.id > base) f,
    ];
    return newer.isEmpty
        ? const UpdateCheck(
            UpdateState.current,
            [],
            'No main file on Nexus is newer than the one this version was '
            'made from.',
          )
        : UpdateCheck(
            UpdateState.update,
            newer,
            '${newer.length} main file${newer.length == 1 ? '' : 's'} on '
            'Nexus newer than the one this version was made from.',
          );
  }
  final theirs = mod.version.trim();
  if (theirs.isEmpty || theirs == depotVersion.trim()) {
    return UpdateCheck(
      UpdateState.current,
      const [],
      'Nexus names version ${theirs.isEmpty ? '(none)' : theirs}, the same as '
      'here. Compared by version text only: this version does not record '
      'the Nexus file it was made from.',
    );
  }
  return UpdateCheck(
    UpdateState.maybe,
    main,
    'Nexus names version $theirs; this is $depotVersion. Compared by version '
    'text only, so this may not be newer: this version does not record the '
    'Nexus file it was made from.',
  );
}

/// The person's Nexus API key, kept in this browser's storage for this
/// origin only.
class NexusKey {
  NexusKey(this._prefs);

  static const _key = 'kuri-pub.nexus-key';

  final SharedPreferences _prefs;

  static Future<NexusKey> open() async =>
      NexusKey(await SharedPreferences.getInstance());

  String? get value {
    final v = _prefs.getString(_key);
    return v == null || v.isEmpty ? null : v;
  }

  Future<void> set(String? key) {
    final k = key?.trim() ?? '';
    return k.isEmpty ? _prefs.remove(_key) : _prefs.setString(_key, k);
  }
}
