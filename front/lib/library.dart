// The library, apart from how it is drawn: works of one or more volumes (冊),
// read from what a depot keeps for kind `book` (docs/media-front.md, "What
// the front needs from the depot"); collections; search that does not care
// which form of a character was typed; and where each device is in each work.

import 'package:flutter/widgets.dart';

import 'depot.dart' show Manifest;

/// The kind a volume of a book is kept under, and a multi-volume work's
/// list (docs/media-front.md).
const bookKind = 'book';

/// The order pages are turned in. A work in vertical Chinese is read right
/// to left: the next page is on the left.
enum Direction {
  ltr,
  rtl;

  static Direction parse(String? s) => s == 'rtl' ? rtl : ltr;
}

/// What one image of a scan holds: one page (half a folio), or a whole
/// opening, two facing pages already. An opening is never paired again.
enum Scan {
  leaf,
  opening;

  static Scan parse(String? s) => s == 'opening' ? opening : leaf;
}

/// One volume: a version of kind `book` whose pages the reader shows.
class Volume {
  const Volume({
    required this.name,
    required this.version,
    required this.label,
    required this.pages,
    this.cover = 1,
  });

  /// The depot's name and version of it.
  final String name;
  final String version;

  /// What a person calls it within its work: 第一冊, 卷一至卷三.
  final String label;
  final int pages;

  /// The page shown as its cover, from 1.
  final int cover;
}

/// A work as a reader sees it: a title and its volumes, in reading order.
class Work {
  const Work({
    required this.key,
    required this.title,
    required this.volumes,
    this.author = '',
    this.edition = '',
    this.collection = const [],
    this.direction = Direction.ltr,
    this.scan = Scan.leaf,
    this.pairFrom = 2,
    this.langs = const [],
  });

  /// The depot name it is known by: a list's for a work in many volumes,
  /// the volume's own for a work in one.
  final String key;
  final String title;
  final List<Volume> volumes;
  final String author;
  final String edition;

  /// Where it is shelved, outermost first: `['史部', '正史']`.
  final List<String> collection;
  final Direction direction;
  final Scan scan;

  /// Two pages side by side start pairing at this page: 1 shows each folio
  /// whole, as the block was cut (1|2, 3|4); 2 shows each opening as the
  /// bound book falls open (1 alone, then 2|3).
  final int pairFrom;

  /// BCP 47 tags of the languages in it: `lzh`, `mnc`, `mn-Mong`.
  final List<String> langs;

  bool get multiVolume => volumes.length > 1;

  /// A work from what the depot keeps: `volumes`, each a version of kind
  /// `book` with files, and for a work in many volumes `list`, the version
  /// with no files whose deps name them in order. A key the list gives
  /// overrides the volume's; the first volume speaks for the work otherwise.
  static Work fromManifests(Manifest? list, List<Manifest> volumes) {
    final first = volumes.first.meta;
    String? say(String key) => list?.meta[key] ?? first[key];
    return Work(
      key: list?.name ?? volumes.first.name,
      title: say('book.title') ?? list?.name ?? volumes.first.name,
      author: say('book.author') ?? '',
      edition: say('book.edition') ?? '',
      collection: [
        for (final s in (say('book.collection') ?? '').split('/'))
          if (s.trim().isNotEmpty) s.trim(),
      ],
      direction: Direction.parse(say('book.direction')),
      scan: Scan.parse(say('book.scan')),
      pairFrom: say('book.pair') == '1' ? 1 : 2,
      langs: [
        for (final s in (say('book.lang') ?? '').split(','))
          if (s.trim().isNotEmpty) s.trim(),
      ],
      volumes: [
        for (final (n, v) in volumes.indexed)
          Volume(
            name: v.name,
            version: v.version,
            label: v.meta['book.volume'] ?? '${n + 1}',
            pages: int.tryParse(v.meta['book.pages'] ?? '') ?? 0,
            cover: int.tryParse(v.meta['book.cover'] ?? '') ?? 1,
          ),
      ],
    );
  }
}

/// Where one device was in a work: which volume (from 0), which page (from
/// 1), and when.
class Position {
  const Position({
    required this.device,
    required this.volume,
    required this.page,
    required this.at,
  });

  final String device;
  final int volume;
  final int page;
  final DateTime at;
}

/// Where the works come from, and how a page of one is drawn. The depot's
/// is a catalogue blob and page images fetched by digest
/// (docs/media-front.md); the prototype's is `SampleLibrary`.
abstract class LibrarySource {
  Future<List<Work>> catalogue();

  /// Page `page` (from 1) of `volume`; `thumb` for a cover or a strip of
  /// small pages, where a smaller image does.
  Widget page(Work work, Volume volume, int page, {bool thumb = false});
}

/// Where each device is in each work. This device's own is written here as
/// it reads; the others' come from wherever the devices share them
/// (docs/media-front.md, "Reading progress").
abstract class ProgressStore {
  /// The name this device goes by beside the others.
  String get device;

  /// Every device's last position in `work`, this one's included.
  Future<List<Position>> positions(String work);

  Future<void> save(String work, Position at);
}

/// Positions held in memory: the prototype's, and the tests'.
class MemoryProgress implements ProgressStore {
  MemoryProgress({
    this.device = 'This browser',
    Map<String, List<Position>>? seed,
  }) : _all = {...?seed};

  @override
  final String device;
  final Map<String, List<Position>> _all;

  @override
  Future<List<Position>> positions(String work) async => [...?_all[work]];

  @override
  Future<void> save(String work, Position at) async {
    _all[work] = [
      for (final p in _all[work] ?? const <Position>[])
        if (p.device != at.device) p,
      at,
    ];
  }
}

/// A collection and those within it, with how many works each holds in
/// all.
class Collection {
  Collection(this.name, this.path);
  final String name;
  final List<String> path;
  final Map<String, Collection> children = {};
  int works = 0;
}

/// The library: its works, the collection and words they are narrowed to,
/// and each work's positions.
class Library extends ChangeNotifier {
  Library(this.source, this.progress, {DateTime Function()? now})
    : _now = now ?? DateTime.now;

  final LibrarySource source;
  final ProgressStore progress;
  final DateTime Function() _now;

  List<Work> works = const [];
  bool loading = false;
  String? error;

  /// The collection shown, outermost first; empty for all of them.
  List<String> collection = const [];
  String query = '';

  final Map<String, List<Position>> _positions = {};

  /// What the person chose in the reader on this device, per work: kept
  /// here so that it outlives the reader.
  final Map<String, Direction> _direction = {};
  final Map<String, bool> _twoPages = {};

  Future<void> load() async {
    loading = true;
    error = null;
    notifyListeners();
    try {
      works = await source.catalogue();
      for (final w in works) {
        _positions[w.key] = await progress.positions(w.key);
      }
    } catch (e) {
      error = 'The library could not be read: $e';
    }
    loading = false;
    notifyListeners();
  }

  void showCollection(List<String> path) {
    collection = path;
    notifyListeners();
  }

  void search(String words) {
    query = words;
    notifyListeners();
  }

  /// The collections, as a tree under a root that holds every work.
  Collection get collections {
    final root = Collection('', const []);
    for (final w in works) {
      root.works++;
      var at = root;
      for (final (n, s) in w.collection.indexed) {
        at = at.children.putIfAbsent(
          s,
          () => Collection(s, w.collection.sublist(0, n + 1)),
        );
        at.works++;
      }
    }
    return root;
  }

  /// The works in the collection shown whose title, author or collection
  /// holds every word of the query, whatever form of a character was typed.
  List<Work> get shown {
    final words = [
      for (final w in fold(query).split(RegExp(r'\s+')))
        if (w.isNotEmpty) w,
    ];
    return [
      for (final w in works)
        if (_within(w.collection, collection) &&
            words.every(fold(_said(w)).contains))
          w,
    ];
  }

  static bool _within(List<String> c, List<String> path) {
    if (path.length > c.length) return false;
    for (var n = 0; n < path.length; n++) {
      if (c[n] != path[n]) return false;
    }
    return true;
  }

  static String _said(Work w) =>
      [w.title, w.author, w.edition, ...w.collection].join(' ');

  /// This device's position in `work`, if it has read it.
  Position? here(Work work) => _positions[work.key]
      ?.where((p) => p.device == progress.device)
      .firstOrNull;

  /// The latest position of another device in `work`, when it is later than
  /// this device's: where the person may want to go on from.
  Position? elsewhere(Work work) {
    final mine = here(work);
    Position? best;
    for (final p in _positions[work.key] ?? const <Position>[]) {
      if (p.device == progress.device) continue;
      if (best == null || p.at.isAfter(best.at)) best = p;
    }
    if (best == null) return null;
    return mine == null || best.at.isAfter(mine.at) ? best : null;
  }

  /// Works any device has read, the latest read first, each with the
  /// position read last.
  List<(Work, Position)> get reading {
    final all = <(Work, Position)>[];
    for (final w in works) {
      Position? last;
      for (final p in _positions[w.key] ?? const <Position>[]) {
        if (last == null || p.at.isAfter(last.at)) last = p;
      }
      if (last != null) all.add((w, last));
    }
    all.sort((a, b) => b.$2.at.compareTo(a.$2.at));
    return all;
  }

  /// Records that this device is at `page` of volume `volume` of `work`.
  Future<void> remember(Work work, int volume, int page) async {
    final at = Position(
      device: progress.device,
      volume: volume,
      page: page,
      at: _now(),
    );
    _positions[work.key] = [
      for (final p in _positions[work.key] ?? const <Position>[])
        if (p.device != at.device) p,
      at,
    ];
    notifyListeners();
    await progress.save(work.key, at);
  }

  /// The direction pages turn in `work` on this device: the work's own
  /// unless the person turned it round here.
  Direction directionOf(Work work) => _direction[work.key] ?? work.direction;

  void turnDirection(Work work) {
    _direction[work.key] = directionOf(work) == Direction.rtl
        ? Direction.ltr
        : Direction.rtl;
    notifyListeners();
  }

  /// Whether `work` is shown two pages at a time here; null leaves it to
  /// the width of the screen.
  bool? twoPagesOf(Work work) => _twoPages[work.key];

  void setTwoPages(Work work, bool on) {
    _twoPages[work.key] = on;
    notifyListeners();
  }
}

/// `text` for comparing: lower case, and each character in the form a
/// search treats as its own. Simplified and variant forms meet their
/// traditional one, so 书目 finds 書目 and 淸 finds 清. The table here is a
/// stand-in, enough for the sample; the real one is OpenCC's, in Rust,
/// applied to the catalogue when it is made and to the query through the
/// front's native library (docs/media-front.md, "Search").
String fold(String text) {
  final out = StringBuffer();
  for (final r in text.toLowerCase().runes) {
    final c = String.fromCharCode(r);
    out.write(_variants[c] ?? c);
  }
  return out.toString();
}

const _variants = {
  '书': '書',
  '图': '圖',
  '国': '國',
  '辑': '輯',
  '汉': '漢',
  '满': '滿',
  '库': '庫',
  '丰': '豐',
  '阁': '閣',
  '经': '經',
  '诗': '詩',
  '记': '記',
  '传': '傳',
  '开': '開',
  '纲': '綱',
  '问': '問',
  '览': '覽',
  '应': '應',
  '寿': '壽',
  '马': '馬',
  '迁': '遷',
  '淸': '清',
  '啓': '啟',
  '启': '啟',
};
