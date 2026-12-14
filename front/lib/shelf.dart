// The patch tab, apart from how it is drawn: what the depot holds for each
// game, as a shelf of covers; where each came from on Nexus; whether Nexus
// has something newer; and publishing a downloaded update.

import 'dart:async';
import 'package:archive/archive.dart';
import 'package:crypto/crypto.dart' show sha256;
import 'package:flutter/foundation.dart';
import 'package:kuri_link/kuri_link.dart' show FaultCode, LinkError;

import 'depot.dart';
import 'front.dart' show size;
import 'nexus.dart';

/// Kinds that hold a list's archive for a mod manager, by the game they are
/// for: `bg3mm` holds BG3 Mod Manager's import of a `mod.bg3` list, under the
/// list's own name and version. They are not shown as items of their own.
const managerKinds = {'bg3mm': 'bg3'};

/// The game a kind is for: its second segment (`mod.bg3` is for `bg3`), or
/// `app` for apps. Empty for a kind that names none.
String gameOf(String kind) {
  final managed = managerKinds[kind];
  if (managed != null) return managed;
  final dot = kind.indexOf('.');
  final head = dot < 0 ? kind : kind.substring(0, dot);
  if (head == 'app') return 'app';
  return dot < 0 ? '' : kind.substring(dot + 1);
}

/// What a person calls the game a kind names.
String gameTitle(String game) =>
    const {
      'bg3': 'Baldur\'s Gate 3',
      'skyrimse': 'Skyrim Special Edition',
      'skyrim': 'Skyrim',
      'eso': 'The Elder Scrolls Online',
      'fallout4': 'Fallout 4',
      'cyberpunk2077': 'Cyberpunk 2077',
      'stardewvalley': 'Stardew Valley',
      'app': 'Apps',
      '': 'Other',
    }[game] ??
    game;

/// The shelves of a game, in the order shown.
enum Section {
  lists('Lists'),
  mods('Mods'),
  patches('Patches'),
  apps('Apps'),
  other('Other');

  const Section(this.title);
  final String title;
}

/// One name on the depot, at the version it is at now: the `stable`
/// channel's, or else the last published.
class Item {
  Item(this.kind, this.name, this.channels, this.manifest);

  final String kind;
  final String name;

  /// Channel → the version it names.
  final Map<String, String> channels;
  Manifest manifest;

  String get version => manifest.version;
  String get game => gameOf(kind);
  NexusRef? get ref => NexusRef.of(manifest.meta);

  /// Where it came from, as its meta says; only an http(s) address.
  Uri? get source {
    final u = Uri.tryParse(manifest.meta['source.url'] ?? '');
    return u != null && (u.scheme == 'https' || u.scheme == 'http') ? u : null;
  }

  Section get section {
    if (manifest.isList) return Section.lists;
    final dot = kind.indexOf('.');
    return switch (dot < 0 ? kind : kind.substring(0, dot)) {
      'mod' => Section.mods,
      'bin' || 'patch' => Section.patches,
      'app' => Section.apps,
      _ => Section.other,
    };
  }

  /// What Nexus says of it, once asked.
  NexusMod? mod;

  /// The last check for an update, and why one failed.
  UpdateCheck? check;
  String? checkError;
  bool checking = false;
}

/// The most bytes of an archive the page reads into memory; a larger one
/// is published from home.
const maxArchiveBytes = 512 << 20;

/// The most bytes the files taken from an archive may unpack to, each and
/// all together: counted as they are unpacked, not as the archive claims,
/// so an archive that unpacks to far more than it says is refused as it
/// grows.
const maxTakenBytes = 1 << 30;

/// An archive the person picked: its name and size, and its bytes once
/// read. The size is known before reading, so a file too large is refused
/// without loading it.
class PickedArchive {
  const PickedArchive(this.name, this.size, this.read);

  PickedArchive.bytes(this.name, Uint8List bytes)
    : size = bytes.length,
      read = (() async => bytes);

  final String name;
  final int size;
  final Future<Uint8List> Function() read;
}

/// A publish the page will not make: why, and how to make it from a
/// machine at home instead.
class PublishFromHome implements Exception {
  const PublishFromHome(
    this.why,
    this.command, {
    this.how =
        'From a machine at home, unpack the archive if there is one, '
        'and run:',
    this.files = const [],
    this.notes = const [],
  });
  final String why;

  /// One command a line, run in their order; where a step needs the one
  /// before it, the line ends in `&&`.
  final String command;

  /// What to do with [command].
  final String how;

  /// The paths the command's DIR has to hold, as the current version has
  /// them; empty where it names no DIR.
  final List<String> files;

  /// What the command does not do, that still has to be done.
  final List<String> notes;

  /// Why, when the page's pairing lacks the methods.
  static const notGranted =
      'This page\'s pairing does not allow publishing (pub/has, pub/put and '
      'pub/publish)';

  @override
  String toString() => '$why. $how\n$command';
}

/// What a publish made, and the lists that still name the version it
/// replaced.
class Published {
  const Published(
    this.item,
    this.version,
    this.previous,
    this.created,
    this.lists,
  );
  final Item item;

  /// The version published, and the one it replaces.
  final String version;
  final String previous;
  final bool created;
  final List<Item> lists;
}

/// An argument for a POSIX shell, quoted whole.
String shellQuote(String s) => "'${s.replaceAll("'", "'\\''")}'";

/// The segment rule of the contract (section 1), as far as a front end
/// checks it before the depot does: why `text` cannot be a version, or
/// null.
String? badSegment(String text) {
  if (text.isEmpty) return 'it is empty';
  if (text.length > 64) return 'it is longer than 64 characters';
  if (RegExp(r'[\x00-\x1f\x7f/\\:<>"|?*]').hasMatch(text)) {
    return 'it holds one of / \\ : < > " | ? * or a control character';
  }
  if (text.endsWith('.') || text.endsWith(' ')) {
    return 'it ends in a dot or a space';
  }
  return null;
}

/// The version after `v` for a list: its last number counted up, or `.1`
/// added where it ends in none.
String nextVersion(String v) {
  final m = RegExp(r'^(.*?)(\d+)$').firstMatch(v);
  if (m == null) return '$v.1';
  return '${m[1]}${int.parse(m[2]!) + 1}';
}

class Shelf extends ChangeNotifier {
  Shelf(this.depot, {required this.fetch, required this.openKeys});

  final Depot depot;
  final Fetch fetch;

  /// Where the person's key is kept; opened once, when first needed.
  final Future<NexusKey> Function() openKeys;
  NexusKey? _keys;
  Future<NexusKey> get _keyStore async => _keys ??= await openKeys();

  List<Item> items = [];

  /// For each manager kind, name → the versions it holds.
  final Map<String, Map<String, Set<String>>> managed = {};

  bool loading = false;
  String? loadError;

  /// The game shown; null until loaded.
  String? game;

  /// A line for the person, after an action.
  String message = '';
  bool messageIsError = false;

  /// Whether this page's pairing may publish, as the depot answered when
  /// the shelf was loaded; null where it could not be asked. Kuri Link does
  /// not tell a page its pairing's methods, so an empty `has` asks: the
  /// gateway refuses a method the pairing lacks whatever its arguments.
  bool? mayPublish;

  /// Nexus with the person's key; null without one.
  Nexus? nexus;
  NexusUser? user;

  void say(String text, {bool error = false}) {
    message = text;
    messageIsError = error;
    notifyListeners();
  }

  /// Games with something on the shelf, and how many items each.
  Map<String, int> get games {
    final out = <String, int>{};
    for (final i in items) {
      out[i.game] = (out[i.game] ?? 0) + 1;
    }
    final keys = out.keys.toList()
      ..sort((a, b) {
        // Apps and things of no game after the games.
        int rank(String g) => g == 'app' ? 1 : (g.isEmpty ? 2 : 0);
        final r = rank(a).compareTo(rank(b));
        return r != 0 ? r : gameTitle(a).compareTo(gameTitle(b));
      });
    return {for (final k in keys) k: out[k]!};
  }

  /// The game's items, by section, each section by name.
  Map<Section, List<Item>> sections(String game) {
    final out = <Section, List<Item>>{};
    for (final i in items.where((i) => i.game == game)) {
      (out[i.section] ??= []).add(i);
    }
    for (final l in out.values) {
      l.sort((a, b) => a.name.toLowerCase().compareTo(b.name.toLowerCase()));
    }
    return {
      for (final s in Section.values)
        if (out[s] != null) s: out[s]!,
    };
  }

  Item? find(String kind, String name) {
    for (final i in items) {
      if (i.kind == kind && i.name == name) return i;
    }
    return null;
  }

  /// A list's members in its order, the load order: each as the shelf
  /// holds it, or null where the shelf does not, with the version the list
  /// names.
  List<(Dep, Item?)> members(Item list) => [
    for (final d in list.manifest.deps) (d, find(d.kind, d.name)),
  ];

  /// Whether a mod manager's archive of `list` at its version is on the
  /// depot: its kind, or null.
  String? managerKindFor(Item list) {
    for (final MapEntry(key: kind, value: names) in managed.entries) {
      if (managerKinds[kind] == list.game &&
          (names[list.name]?.contains(list.version) ?? false)) {
        return kind;
      }
    }
    return null;
  }

  /// Lists on the shelf that name `item` at `version`.
  List<Item> listsNaming(Item item, String version) => [
    for (final l in items)
      if (l.manifest.isList &&
          l.manifest.deps.any(
            (d) =>
                d.kind == item.kind && d.name == item.name && d.req == version,
          ))
        l,
  ];

  /// Reads the key kept in this browser, then the depot, then what Nexus
  /// says of each item.
  Future<void> load() async {
    loading = true;
    loadError = null;
    notifyListeners();
    try {
      final key = (await _keyStore).value;
      if (key != null && nexus?.key != key) nexus = Nexus(fetch, key);
      items = await _readDepot();
      mayPublish = await _askMayPublish();
      final shown = games.keys;
      if (game == null || !shown.contains(game)) {
        game = shown.isEmpty ? null : shown.first;
      }
    } catch (e) {
      loadError = '$e';
    } finally {
      loading = false;
      notifyListeners();
    }
    unawaited(_askNexus(items));
  }

  /// Whether this page's pairing may publish: true, false, or null where
  /// the depot did not answer. Kuri Link tells a page nothing of its
  /// pairing, so this asks the gateway, which refuses a method the pairing
  /// lacks before it reads the arguments. Publishing takes `has`, `put` and
  /// `publish`, and `has` alone is no answer, since a read-only pairing
  /// holds it too. So each is asked with arguments the depot must refuse,
  /// and nothing is recorded: no digests; an empty blob under a digest no
  /// bytes hash to, which the depot keeps nothing of; an empty manifest.
  Future<bool?> _askMayPublish() async {
    for (final ask in <Future<Object?> Function()>[
      () => depot.has(const []),
      () => depot.put(_noBlob, Uint8List(0)),
      () => depot.publish(const {}),
    ]) {
      final reached = await _reaches(ask);
      if (reached != true) return reached;
    }
    return true;
  }

  /// A digest of no content: the depot cannot hold it, so a `put` under it
  /// is refused at the end for its bytes.
  static const _noBlob = Digest(
    'sha256',
    '0000000000000000000000000000000000000000000000000000000000000000',
  );

  /// Whether the gateway let `ask` through to the depot.
  Future<bool?> _reaches(Future<Object?> Function() ask) async {
    try {
      await ask();
      return true;
    } on LinkError catch (e) {
      if (e.fault == FaultCode.denied || e.fault == FaultCode.methodNotFound) {
        return false;
      }
      // Arguments that did not fit: the method was reached. Anything else
      // (no answer, no back end) says nothing of the pairing.
      return e.fault == FaultCode.badRequest ? true : null;
    } on DepotFault {
      return true;
    } on Object {
      return null;
    }
  }

  Future<List<Item>> _readDepot() async {
    managed.clear();
    final jobs = <Future<Item?> Function()>[];
    for (final k in await depot.kinds()) {
      String? after;
      do {
        final page = await depot.list(k.kind, after: after);
        for (final n in page.items) {
          if (managerKinds.containsKey(k.kind)) {
            jobs.add(() async {
              (managed[k.kind] ??= {})[n.name] = {
                for (final v in await _allVersions(k.kind, n.name)) v.version,
              };
              return null;
            });
          } else {
            jobs.add(() => _item(k.kind, n));
          }
        }
        after = page.next;
      } while (after != null);
    }
    final out = await _pooled(jobs, 6);
    return [for (final i in out) ?i];
  }

  Future<Item?> _item(String kind, NameEntry n) async {
    var version = n.channels['stable'];
    if (version == null) {
      final all = await _allVersions(kind, n.name);
      if (all.isEmpty) return null;
      version = all.last.version;
    }
    return Item(
      kind,
      n.name,
      n.channels,
      await depot.manifest(kind, n.name, version),
    );
  }

  Future<List<VersionEntry>> _allVersions(String kind, String name) async {
    final out = <VersionEntry>[];
    String? after;
    do {
      final page = await depot.versions(kind, name, after: after);
      out.addAll(page.items);
      after = page.next;
    } while (after != null);
    return out;
  }

  static Future<List<T>> _pooled<T>(
    List<Future<T> Function()> jobs,
    int width,
  ) async {
    final out = List<T?>.filled(jobs.length, null);
    var next = 0;
    Future<void> worker() async {
      while (next < jobs.length) {
        final at = next++;
        out[at] = await jobs[at]();
      }
    }

    await Future.wait([for (var i = 0; i < width; i++) worker()]);
    return out.cast<T>();
  }

  Future<void> _askNexus(List<Item> items) async {
    final nexus = this.nexus;
    if (nexus == null) return;
    for (final i in items) {
      final ref = i.ref;
      if (ref == null || i.mod != null) continue;
      try {
        final mod = await nexus.mod(ref.game, ref.mod);
        // The key was forgotten or replaced meanwhile: what this one
        // fetched is no longer to be shown, and the rest not asked.
        if (!identical(this.nexus, nexus)) return;
        i.mod = mod;
        notifyListeners();
      } on NexusError catch (e) {
        if (!identical(this.nexus, nexus)) return;
        if (e.status == 401 || e.status == 429) {
          say('$e', error: true);
          return;
        }
      }
    }
  }

  /// Keeps `key` in this browser, once Nexus accepts it; null or empty
  /// forgets the one kept. The key goes to Nexus only.
  Future<void> setKey(String? key) async {
    final k = key?.trim() ?? '';
    if (k.isEmpty) {
      await (await _keyStore).set(null);
      nexus = null;
      user = null;
      for (final i in items) {
        i.mod = null;
      }
      say('The Nexus key is forgotten in this browser');
      return;
    }
    final candidate = Nexus(fetch, k);
    final who = await candidate.validate();
    await (await _keyStore).set(k);
    nexus = candidate;
    user = who;
    say(
      'Nexus key kept in this browser, for ${who.name}'
      '${who.premium ? ' (Premium)' : ''}',
    );
    unawaited(_askNexus(items));
  }

  /// Asks Nexus whether it has something newer than `item`'s version.
  Future<UpdateCheck?> checkFor(Item item) async {
    final ref = item.ref, nexus = this.nexus;
    if (ref == null || nexus == null) return null;
    item.checking = true;
    item.checkError = null;
    notifyListeners();
    try {
      final mod = item.mod ?? await nexus.mod(ref.game, ref.mod);
      // A key forgotten or replaced while the mod was asked for must not
      // be sent again.
      if (!identical(this.nexus, nexus)) return null;
      final files = await nexus.files(ref.game, ref.mod);
      if (!identical(this.nexus, nexus)) return null;
      item.mod = mod;
      return item.check = checkUpdate(
        ref: ref,
        depotVersion: item.version,
        mod: mod,
        files: files,
      );
    } on NexusError catch (e) {
      item.checkError = '$e';
      // The key is refused or spent: asking again for each item would
      // only say so again.
      if (e.status == 401 || e.status == 429) say('$e', error: true);
      return null;
    } catch (e) {
      item.checkError = '$e';
      return null;
    } finally {
      item.checking = false;
      notifyListeners();
    }
  }

  /// Checks every item of `game` from Nexus, one after another, until
  /// Nexus refuses the key or its limit is reached.
  Future<void> checkAll(String game) async {
    messageIsError = false;
    for (final i in items.where((i) => i.game == game && i.ref != null)) {
      await checkFor(i);
      if (messageIsError) return;
    }
  }

  /// Publishes, from `archive` (a .zip as downloaded), a new version of
  /// `item` as `version`: each file the current version has is taken from
  /// the archive by its path, or else by the end of its path where exactly
  /// one folder of the archive holds it. Its meta is the current version's,
  /// with `nexus.file` set to `file`'s id when the archive is that Nexus
  /// file, and dropped otherwise, since the old one would no longer be
  /// true. What the page will not do is a [PublishFromHome], with the
  /// command that does it.
  Future<Published> publishArchive(
    Item item,
    PickedArchive archive, {
    required String version,
    NexusFile? file,
  }) async {
    final why = badSegment(version);
    if (why != null) {
      throw ArgumentError('"$version" cannot be a version: $why');
    }
    // Refused before the archive is read, which it would be for nothing.
    if (mayPublish == false) {
      throw await fromHome(item, version: version, file: file);
    }
    final known = await _allVersions(item.kind, item.name);
    if (known.any((v) => v.version == version)) {
      throw StateError(
        '${item.name} $version is on the depot already; a version is never '
        'replaced, so give this one another',
      );
    }
    final prev = item.manifest;
    final meta = {...prev.meta}..remove('nexus.file');
    if (file != null) meta['nexus.file'] = '${file.id}';
    final command = uploadCommand(item.kind, item.name, version, meta: meta);
    final large = tooLarge(item, archive, version, file: file);
    if (large != null) throw large;
    final files = _take(prev, await archive.read(), command, takenLimit);
    try {
      final digests = [for (final f in files) f.digest];
      final present = <bool>[];
      for (var at = 0; at < digests.length; at += 1024) {
        final end = at + 1024 < digests.length ? at + 1024 : digests.length;
        present.addAll(await depot.has(digests.sublist(at, end)));
      }
      for (var i = 0; i < files.length; i++) {
        if (present[i]) continue;
        say('Uploading ${files[i].path}…');
        await depot.put(files[i].digest, files[i].bytes);
      }
      final r = await depot.publish({
        'format': 1,
        'kind': item.kind,
        'name': item.name,
        'version': version,
        'files': [
          for (final f in files)
            {'path': f.path, 'digest': f.digest.toWire(), 'size': f.size},
        ],
        if (meta.isNotEmpty) 'meta': meta,
        if (prev.target != null) 'target': prev.target,
        if (prev.deps.isNotEmpty)
          'deps': [
            for (final d in prev.deps)
              {'kind': d.kind, 'name': d.name, 'req': d.req},
          ],
        'origin': {'type': 'upload'},
      });
      final previous = item.version;
      // The shelf shows a name at its stable channel where it has one, and
      // a publish does not move it: the item stays as a reload shows it.
      if (item.channels['stable'] == null) {
        item.manifest = await depot.manifest(item.kind, item.name, version);
        item.check = null;
      }
      final lists = listsNaming(item, previous);
      say(
        '${item.name} $version is published${r.created ? '' : ' (it was '
                  'there already)'}',
      );
      return Published(item, version, previous, r.created, lists);
    } on LinkError catch (e) {
      if (e.fault == FaultCode.denied || e.fault == FaultCode.methodNotFound) {
        mayPublish = false;
        notifyListeners();
        throw await fromHome(item, version: version, file: file);
      }
      rethrow;
    }
  }

  /// How to publish `item` as `version` from a machine at home, which this
  /// page's pairing cannot: its files into a folder and the upload, then
  /// for each list naming the version it replaces, the list's next version
  /// and the list's channels moved to it. `VERSION` stands in for a version
  /// not known yet.
  Future<PublishFromHome> fromHome(
    Item item, {
    String version = '',
    NexusFile? file,
  }) async {
    final v = version.isEmpty || badSegment(version) != null
        ? 'VERSION'
        : version;
    final meta = {...item.manifest.meta}..remove('nexus.file');
    if (file != null) meta['nexus.file'] = '${file.id}';
    final lines = [uploadCommand(item.kind, item.name, v, meta: meta)];
    final notes = <String>[];
    for (final l in listsNaming(item, item.version)) {
      final old = l.manifest;
      if (old.target != null) {
        // kuri-pub-upload writes no target: its list would be another.
        notes.add(
          '${l.name} ${l.version} names ${item.name} ${item.version} and '
          'has a target, which kuri-pub-upload does not write: its next '
          'version is published another way',
        );
        continue;
      }
      // A list whose versions cannot be read now is named, not fatal: the
      // item's own upload still stands, and the person is not left with
      // only an error.
      final Set<String> known;
      try {
        known = {for (final k in await _allVersions(l.kind, l.name)) k.version};
      } on Object catch (e) {
        notes.add(
          '${l.name} ${l.version} names ${item.name} ${item.version}, but '
          'its versions could not be read ($e): publish its next version '
          'once the depot answers',
        );
        continue;
      }
      var next = nextVersion(l.version);
      while (known.contains(next)) {
        next = nextVersion(next);
      }
      lines.add(
        uploadCommand(
          l.kind,
          l.name,
          next,
          dir: null,
          meta: old.meta,
          deps: [
            for (final d in old.deps)
              {
                'kind': d.kind,
                'name': d.name,
                'req':
                    d.kind == item.kind &&
                        d.name == item.name &&
                        d.req == item.version
                    ? v
                    : d.req,
              },
          ],
        ),
      );
      for (final MapEntry(key: channel, value: at) in l.channels.entries) {
        if (at != l.version) continue;
        lines.add(
          'kuri-pub-channel STATE ${shellQuote(l.kind)} '
          '${shellQuote(l.name)} ${shellQuote(channel)} ${shellQuote(next)} '
          '--from ${shellQuote(l.version)}',
        );
      }
    }
    final into = file != null
        ? 'download ${file.fileName} from Nexus and unpack it so that one '
              'folder, DIR, holds the files below at these paths'
        : 'put the new files in one folder, DIR, at the paths below';
    return PublishFromHome(
      PublishFromHome.notGranted,
      // Each step only once the one before it has worked: a channel moved
      // after a failed list upload would go to a version someone else made.
      lines.join(' &&\n'),
      how:
          'From a machine at home, $into, and run'
          '${v == 'VERSION' ? ' (VERSION is the new version\'s name)' : ''}:',
      files: [for (final f in item.manifest.files) f.path],
      notes: notes,
    );
  }

  /// Why `archive` is too large for the page to read, with the command
  /// that publishes it as `version` from home; null if it is not.
  PublishFromHome? tooLarge(
    Item item,
    PickedArchive archive,
    String version, {
    NexusFile? file,
  }) {
    if (archive.size <= maxArchiveBytes) return null;
    final meta = {...item.manifest.meta}..remove('nexus.file');
    if (file != null) meta['nexus.file'] = '${file.id}';
    return PublishFromHome(
      '${archive.name} is ${size(archive.size)}; the page reads archives of '
      'up to ${size(maxArchiveBytes)}',
      uploadCommand(
        item.kind,
        item.name,
        version.isEmpty ? 'VERSION' : version,
        meta: meta,
      ),
      files: [for (final f in item.manifest.files) f.path],
    );
  }

  /// The files of `prev` as `archive` holds them now: by the same path, or
  /// else by the end of a path where exactly one entry ends so. Each is
  /// unpacked under [maxTakenBytes], and all of them together.
  static List<_Blob> _take(
    Manifest prev,
    Uint8List archive,
    String command,
    int limit,
  ) {
    if (prev.files.isEmpty) {
      throw StateError('a list has no files to take from an archive');
    }
    if (archive.length < 4 ||
        archive[0] != 0x50 ||
        archive[1] != 0x4b ||
        archive[2] != 0x03 ||
        archive[3] != 0x04) {
      throw PublishFromHome(
        'Only a .zip can be read here, and this is not one (a .7z or .rar '
        'is unpacked at home)',
        command,
        files: [for (final f in prev.files) f.path],
      );
    }
    // Every entry, not one per path: a zip can hold two entries under one
    // name, and which of them the mod's author meant is not for the page to
    // guess, so such a path is as ambiguous as two that differ in case.
    final entries = <(String, ArchiveFile)>[];
    for (final e in ZipDecoder().decodeBytes(archive).files) {
      if (!e.isFile || e.isSymbolicLink) continue;
      var path = e.name.replaceAll('\\', '/');
      while (path.startsWith('./')) {
        path = path.substring(2);
      }
      while (path.startsWith('/')) {
        path = path.substring(1);
      }
      entries.add((path, e));
    }
    final missing = <String>[], ambiguous = <String>[];
    final chosen = <(String, ArchiveFile)>[];
    for (final f in prev.files) {
      final want = f.path.toLowerCase();
      final exact = [
        for (final (key, value) in entries)
          if (key.toLowerCase() == want) value,
      ];
      final found = exact.isNotEmpty
          ? exact
          : [
              for (final (key, value) in entries)
                if (key.toLowerCase().endsWith('/$want')) value,
            ];
      switch (found) {
        case []:
          missing.add(f.path);
        case [final one]:
          chosen.add((f.path, one));
        default:
          ambiguous.add(
            '${f.path} (${[for (final e in found) e.name].join(', ')})',
          );
      }
    }
    if (missing.isNotEmpty || ambiguous.isNotEmpty) {
      throw StateError(
        [
          if (missing.isNotEmpty)
            'The archive lacks ${missing.join(', ')}, which the current '
                'version has',
          if (ambiguous.isNotEmpty)
            'The archive holds ${ambiguous.join('; ')}: which one is meant '
                'is not clear',
        ].join('; '),
      );
    }
    var left = limit;
    return [
      for (final (path, entry) in chosen)
        () {
          final out = _CappedOutput(left);
          try {
            entry.decompress(out);
          } on _TooLarge {
            throw PublishFromHome(
              'The archive unpacks to more than ${size(limit)}, '
              'more than the page holds',
              command,
              files: [for (final f in prev.files) f.path],
            );
          }
          final bytes = Uint8List.fromList(out.getBytes());
          entry.clear();
          left -= bytes.length;
          return _Blob(
            path,
            Digest('sha256', sha256.convert(bytes).toString()),
            bytes,
          );
        }(),
    ];
  }

  /// The command that publishes what the page would have, from home.
  static String uploadCommand(
    String kind,
    String name,
    String version, {
    String? dir = 'DIR',
    Map<String, String> meta = const {},
    List<Map<String, String>> deps = const [],
  }) => [
    'kuri-pub-upload STATE',
    shellQuote(kind),
    shellQuote(name),
    shellQuote(version),
    ?dir,
    for (final d in deps)
      '--dep ${shellQuote(d['kind']!)} ${shellQuote(d['name']!)} '
          '${shellQuote(d['req']!)}',
    for (final MapEntry(:key, :value) in meta.entries)
      '--meta ${shellQuote(key)} ${shellQuote(value)}',
  ].join(' ');

  /// Publishes the next version of `list`, naming the version `p` made
  /// where it named the one `p` replaced, and moves each of the list's
  /// channels that was at its old version to the new one. Where that
  /// version is published already, as by an earlier try whose channel
  /// moves failed, it is not published again: the moves resume. Its mod
  /// manager's archive is made apart, at home (kuri-pub-bg3mm), since it
  /// needs the packages' bytes.
  Future<String> bumpList(Item list, Published p) async {
    final old = list.manifest, item = p.item;
    final deps = [
      for (final d in old.deps)
        {
          'kind': d.kind,
          'name': d.name,
          'req':
              d.kind == item.kind && d.name == item.name && d.req == p.previous
              ? p.version
              : d.req,
        },
    ];
    bool same(Manifest m) =>
        m.isList &&
        mapEquals(m.meta, old.meta) &&
        mapEquals(m.target, old.target) &&
        m.deps.length == deps.length &&
        [
          for (final (i, d) in m.deps.indexed)
            d.kind == deps[i]['kind'] &&
                d.name == deps[i]['name'] &&
                d.req == deps[i]['req'],
        ].every((b) => b);
    final known = await _allVersions(list.kind, list.name);
    final at = known.indexWhere((v) => v.version == old.version);
    String? version;
    // Published since the old version, with exactly these members, meta
    // and target: an earlier try's.
    for (final v in known.skip(at + 1)) {
      final m = await depot.manifest(list.kind, list.name, v.version);
      if (same(m)) version = v.version;
    }
    var next = nextVersion(old.version);
    while (known.any((v) => v.version == next)) {
      next = nextVersion(next);
    }
    try {
      if (version == null) {
        version = next;
        await depot.publish({
          'format': 1,
          'kind': list.kind,
          'name': list.name,
          'version': version,
          'files': const <Object>[],
          'deps': deps,
          if (old.meta.isNotEmpty) 'meta': old.meta,
          if (old.target != null) 'target': old.target,
          'origin': {'type': 'upload'},
        });
      }
    } on LinkError catch (e) {
      if (e.fault == FaultCode.denied || e.fault == FaultCode.methodNotFound) {
        throw PublishFromHome(
          PublishFromHome.notGranted,
          uploadCommand(
            list.kind,
            list.name,
            version ?? next,
            dir: null,
            deps: deps,
            meta: old.meta,
          ),
        );
      }
      rethrow;
    }
    final published = version;
    final moved = <String>[];
    // The channels at the old version not yet moved, nor found elsewhere.
    final left = [
      for (final MapEntry(key: channel, value: at) in list.channels.entries)
        if (at == old.version) channel,
    ];
    try {
      for (final channel in [...left]) {
        final now = await depot.onChannel(list.kind, list.name, channel);
        if (now == null || now.version != old.version) {
          left.remove(channel);
          continue;
        }
        await depot.setChannel(
          list.kind,
          list.name,
          channel,
          published,
          expect: now.seq,
        );
        list.channels[channel] = published;
        moved.add(channel);
        left.remove(channel);
      }
    } on LinkError catch (e) {
      if (e.fault == FaultCode.denied || e.fault == FaultCode.methodNotFound) {
        // The version is on the depot: an upload would not move a channel,
        // and for a list with a target it would describe another manifest.
        // Each command carries --from the old version, so a channel moved
        // on by someone else before it is run is left alone. Those already
        // moved on are not named at all; one that cannot be asked now is
        // named, --from guarding it, so the notice is not lost.
        for (final channel in [...left]) {
          try {
            final now = await depot.onChannel(list.kind, list.name, channel);
            if (now == null || now.version != old.version) {
              left.remove(channel);
            }
          } on Object catch (_) {}
        }
        throw PublishFromHome(
          '${list.name} $published is published'
          '${moved.isEmpty ? '' : ', and ${moved.join(', ')} moved to it'}'
          ', but this page\'s pairing does not allow moving channels '
          '(pub/set_channel)',
          [
            for (final c in left)
              'kuri-pub-channel STATE ${shellQuote(list.kind)} '
                  '${shellQuote(list.name)} ${shellQuote(c)} '
                  '${shellQuote(published)} --from ${shellQuote(old.version)}',
          ].join('\n'),
          how: 'From a machine at home, move it with:',
        );
      }
      rethrow;
    }
    // As a reload shows it: at its stable channel, or else the newest.
    final shown = list.channels['stable'] ?? published;
    if (shown != old.version) {
      list.manifest = await depot.manifest(list.kind, list.name, shown);
    }
    final line =
        '${list.name} $published is published'
        '${moved.isEmpty ? '' : ', and ${moved.join(', ')} moved to it'}';
    say(line);
    return line;
  }

  /// Delivers `item` at its version to the depot's share.
  Future<List<Delivered>> deliver(Item item, Layout layout) =>
      _delivering(() => depot.deliver([item.manifest.digest], layout));

  /// Delivers the mod manager's archive of `list` at its version.
  Future<List<Delivered>> deliverForManager(Item list) => _delivering(() async {
    final kind = managerKindFor(list);
    if (kind == null) {
      throw StateError(
        'No mod manager archive of ${list.name} ${list.version} is on '
        'the depot',
      );
    }
    final m = await depot.manifest(kind, list.name, list.version);
    return depot.deliver([m.digest], Layout.tree);
  });

  bool delivering = false;

  /// [maxTakenBytes], lowered by a test.
  @visibleForTesting
  int takenLimit = maxTakenBytes;

  Future<List<Delivered>> _delivering(
    Future<List<Delivered>> Function() go,
  ) async {
    delivering = true;
    say('Delivering…');
    try {
      final done = await go();
      final files = done.fold(0, (n, d) => n + d.files);
      final copied = done.fold(0, (n, d) => n + d.copied);
      say(
        'Delivered to the share: ${done.length} version'
        '${done.length == 1 ? '' : 's'}, $files file${files == 1 ? '' : 's'}'
        ' ($copied copied now)${done.length == 1 ? ', in ${done.single.dir}' : ''}',
      );
      return done;
    } catch (e) {
      say('$e', error: true);
      rethrow;
    } finally {
      delivering = false;
      notifyListeners();
    }
  }
}

class _TooLarge implements Exception {}

/// Holds what an entry unpacks to, and stops it past `cap` bytes, however
/// large the archive says the entry is.
class _CappedOutput extends OutputMemoryStream {
  _CappedOutput(this.cap) : super(size: 1 << 16);

  final int cap;

  void _check() {
    if (length > cap) throw _TooLarge();
  }

  @override
  void reserve(int total) {
    // What the archive claims: grown into only as far as it is true.
    if (total <= cap) super.reserve(total);
  }

  @override
  void writeByte(int value) {
    super.writeByte(value);
    _check();
  }

  @override
  void writeBytes(List<int> bytes, {int? length}) {
    if (this.length + (length ?? bytes.length) > cap) throw _TooLarge();
    super.writeBytes(bytes, length: length);
  }

  @override
  void writeStream(InputStream stream) {
    if (length + stream.length > cap) throw _TooLarge();
    super.writeStream(stream);
  }

  @override
  void writeBackReference(int distance, int count) {
    if (length + count > cap) throw _TooLarge();
    super.writeBackReference(distance, count);
  }
}

class _Blob {
  _Blob(this.path, this.digest, this.bytes);
  final String path;
  final Digest digest;
  final Uint8List bytes;
  int get size => bytes.length;
}
