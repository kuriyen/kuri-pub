// The library, apart from how it is drawn: works of one or more volumes (冊),
// from the home's library (lib/home_library.dart) or the sample; collections;
// search that does not care which form of a character was typed; and where
// each device or person is in each work.

import 'dart:async';

import 'package:flutter/widgets.dart';

import 'depot.dart' show DepotFault, Manifest;
import 'library_client.dart' show Format, ListItem, libraryTrouble, maxQuery;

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
    this.chapter,
    this.format = Format.images,
  });

  /// The depot's name and version of it; empty in the home's library.
  final String name;
  final String version;

  /// The home's library's id for it: there a volume of the reader is a
  /// chapter.
  final int? chapter;

  /// How its pages are read. The reader shows only images and PDFs.
  final Format format;

  /// Whether the reader shows it: pages, as images.
  bool get readable => format.readable && pages > 0;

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
    this.series,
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

  /// The home's library's id for it. Its volumes are not known until it is
  /// opened ([LibrarySource.open]).
  final int? series;

  bool get multiVolume => volumes.length > 1;

  Work withVolumes(List<Volume> volumes) => Work(
    key: key,
    title: title,
    volumes: volumes,
    author: author,
    edition: edition,
    collection: collection,
    direction: direction,
    scan: scan,
    pairFrom: pairFrom,
    langs: langs,
    series: series,
  );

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

/// What a shelf a source keeps itself holds.
enum ShelfKind { wanted, collection, readingList }

/// A shelf a source keeps itself: what the person wants to read, a
/// collection of works, or a reading list of chapters; with how many it
/// holds, where the source says.
class LibraryShelf {
  const LibraryShelf(this.kind, this.title, {this.id = 0, this.count});

  final ShelfKind kind;
  final String title;

  /// The source's id for it.
  final int id;
  final int? count;

  @override
  bool operator ==(Object other) =>
      other is LibraryShelf && other.kind == kind && other.id == id;

  @override
  int get hashCode => Object.hash(kind, id);
}

/// Where the works come from, and how a page of one is drawn: the home's
/// library (`HomeLibrary`), or the sample (`SampleLibrary`).
abstract class LibrarySource {
  /// Page `page` (from 1) of the works, or of those on shelf `on`, and
  /// whether more follow.
  Future<({List<Work> works, bool more})> catalogue({
    int page = 1,
    LibraryShelf? on,
  });

  /// Whether the source keeps shelves of its own ([shelves]). The sample's
  /// collections come from its works' meta instead.
  bool get keepsShelves => false;

  /// The shelves the source keeps.
  Future<List<LibraryShelf>> shelves() async => const [];

  /// The chapters on a reading list, in its order.
  Future<List<ListItem>> listed(LibraryShelf list) async => const [];

  /// The works whose names hold `words`, for a source that keeps its own
  /// shelves and so searches itself.
  Future<List<Work>> search(String words) async => const [];

  /// Whether the person wants to read `work`; null for a source that
  /// keeps no such list.
  Future<bool?> wants(Work work) async => null;

  /// Puts `work` on what the person wants to read, or takes it off.
  Future<void> want(Work work, bool on) async {}

  /// The work a chapter on a reading list is in, its volumes not yet known.
  Work workOf(ListItem item) => throw UnsupportedError('no reading lists');

  /// `work` with its volumes, for a source whose catalogue leaves them out.
  Future<Work> open(Work work) async => work;

  /// Page `page` (from 1) of `volume`; `thumb` for a cover or a strip of
  /// small pages, where a smaller image does.
  Widget page(Work work, Volume volume, int page, {bool thumb = false});

  /// What stands for `work` on the shelf: its first volume's cover page.
  Widget cover(Work work) {
    final first = work.volumes.first;
    return page(work, first, first.cover, thumb: true);
  }

  /// Fetches page `page` of `volume` ahead of it being shown, where pages
  /// are fetched.
  void prefetch(Work work, Volume volume, int page) {}
}

/// Where each device, or the person, is in each work. This device's own is
/// written here as it reads; the others' come from wherever the devices
/// share them (docs/media-front.md, "Reading progress").
abstract class ProgressStore {
  /// The name this device goes by beside the others.
  String get device;

  /// Every device's last position in `work`, this one's included. A store
  /// may say nothing of a work whose volumes are not known yet.
  Future<List<Position>> positions(Work work);

  /// Keeps `at` as where this device is in `work`; `through` once the
  /// last page of its volume has been on the screen.
  Future<void> save(Work work, Position at, {bool through = false});

  /// Writes what [save] was given and is not written yet.
  Future<void> flush() async {}

  /// Why a place in `work` given to [save] is not written, if one is not:
  /// it is kept, and tried again at the next [flush].
  Object? unwrittenIn(Work work) => null;

  /// The page (from 1) to open volume `volume` of `work` at, when it is
  /// opened by itself rather than where the person goes on.
  Future<int> pageIn(Work work, int volume) async => 1;
}

/// Positions held in memory: the prototype's, and the tests'.
class MemoryProgress extends ProgressStore {
  MemoryProgress({
    this.device = 'This browser',
    Map<String, List<Position>>? seed,
  }) : _all = {...?seed};

  @override
  final String device;
  final Map<String, List<Position>> _all;

  @override
  Future<List<Position>> positions(Work work) async => [...?_all[work.key]];

  @override
  Future<void> save(Work work, Position at, {bool through = false}) async {
    _all[work.key] = [
      for (final p in _all[work.key] ?? const <Position>[])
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
  Library(
    this.source,
    this.progress, {
    DateTime Function()? now,
    (LibrarySource, ProgressStore)? fallback,
  }) : _now = now ?? DateTime.now,
       _fallback = fallback;

  LibrarySource source;
  ProgressStore progress;
  final DateTime Function() _now;

  /// What is shown instead when the source cannot be read: the sample.
  (LibrarySource, ProgressStore)? _fallback;

  List<Work> works = const [];
  bool loading = false;
  String? error;

  /// Why the sample is shown in place of the library, in words.
  String? notice;

  /// Whether the source has more works than those read so far, and the
  /// last page of them read.
  bool more = false;
  int _page = 0;
  bool loadingMore = false;
  String? moreError;

  /// The shelves the source keeps, and the one shown; none for all works.
  List<LibraryShelf> shelves = const [];
  LibraryShelf? shelf;

  /// The chapters on the reading list shown.
  List<ListItem> listed = const [];

  /// Whether the person wants to read each work opened, where known.
  final Map<String, bool> _wanted = {};

  /// Whether the person wants to read `work`; null where it is not known.
  bool? wants(Work work) => _wanted[work.key];

  /// Per work, how many times what is known of its want, and of its place,
  /// has been asked for or set: an answer to an earlier turn that comes
  /// after a later one began is dropped, so it never undoes what is newer.
  final Map<String, int> _wantTurns = {};
  final Map<String, int> _placeTurns = {};

  static int _turn(Map<String, int> turns, String key) =>
      turns[key] = (turns[key] ?? 0) + 1;

  /// Puts `work` on what the person wants to read, or takes it off. A
  /// refusal goes up, and nothing changes here.
  Future<void> want(Work work, bool on) async {
    _turn(_wantTurns, work.key);
    await source.want(work, on);
    _turn(_wantTurns, work.key);
    _wanted[work.key] = on;
    notifyListeners();
    if (shelf?.kind == ShelfKind.wanted) await showShelf(shelf);
  }

  /// Why the shelf shown could not be read, in words.
  String? shelfError;
  int _shelving = 0;

  /// Every work read from the source so far, by key: those on the shelf
  /// shown, and those opened from elsewhere.
  final Map<String, Work> _known = {};

  /// The collection shown, outermost first; empty for all of them.
  List<String> collection = const [];
  String query = '';

  final Map<String, List<Position>> _positions = {};

  /// What the person chose in the reader on this device, per work: kept
  /// here so that it outlives the reader.
  final Map<String, Direction> _direction = {};
  final Map<String, bool> _twoPages = {};

  /// Reads the first page of works; the sample instead, if there is one,
  /// where the source cannot be read.
  Future<void> load() async {
    loading = true;
    error = null;
    final mine = _shelving;
    notifyListeners();
    try {
      final first = await source.catalogue();
      final learned = await _learn(first.works);
      // A shelf chosen meanwhile shows its own works.
      if (mine == _shelving) {
        works = learned;
        more = first.more;
        _page = 1;
      }
      if (source.keepsShelves) {
        try {
          shelves = await source.shelves();
        } catch (_) {
          // All the works are still there; only the shelves are missing.
        }
      }
    } catch (e) {
      // A shelf chosen meanwhile says itself how it went.
      if (mine != _shelving) return;
      final fallback = _fallback;
      if (fallback != null) {
        _fallback = null;
        notice = libraryTrouble(e);
        source = fallback.$1;
        progress = fallback.$2;
        return load();
      }
      error = libraryTrouble(e);
    }
    // The shelves are known either way; whether it is loading, only the
    // last shelf chosen says.
    if (mine == _shelving) loading = false;
    notifyListeners();
  }

  /// Reads the next page of works on the shelf shown. A page that comes
  /// once another shelf is shown is dropped.
  Future<void> loadMore() async {
    if (!more || loadingMore) return;
    final mine = _shelving;
    loadingMore = true;
    moreError = null;
    notifyListeners();
    try {
      final next = await source.catalogue(page: _page + 1, on: shelf);
      if (mine != _shelving) return;
      final learned = await _learn(next.works);
      if (mine != _shelving) return;
      works = [...works, ...learned];
      more = next.more;
      _page++;
    } catch (e) {
      if (mine != _shelving) return;
      moreError = libraryTrouble(e);
    }
    loadingMore = false;
    notifyListeners();
  }

  /// `some`, as read from the source, with each work known already, and
  /// opened since, in place of the source's: its volumes and positions
  /// are kept, and only a work new here is asked its positions.
  Future<List<Work>> _learn(List<Work> some) async {
    final all = <Work>[];
    for (final w in some) {
      final known = _known[w.key];
      if (known != null && known.volumes.isNotEmpty) {
        all.add(known);
        continue;
      }
      _known[w.key] = w;
      final turn = _turn(_placeTurns, w.key);
      final places = await progress.positions(w);
      if (turn == _placeTurns[w.key]) _positions[w.key] = places;
      all.add(w);
    }
    return all;
  }

  /// Shows shelf `on`, or all works for none: its first page of works, or
  /// a reading list's chapters.
  Future<void> showShelf(LibraryShelf? on) async {
    final mine = ++_shelving;
    shelf = on;
    works = const [];
    listed = const [];
    more = false;
    loadingMore = false;
    moreError = null;
    shelfError = null;
    loading = true;
    notifyListeners();
    try {
      if (on != null && on.kind == ShelfKind.readingList) {
        final items = await source.listed(on);
        if (mine != _shelving) return;
        listed = items;
      } else {
        final first = await source.catalogue(on: on);
        if (mine != _shelving) return;
        final learned = await _learn(first.works);
        if (mine != _shelving) return;
        works = learned;
        more = first.more;
        _page = 1;
      }
    } catch (e) {
      if (mine != _shelving) return;
      shelfError = libraryTrouble(e);
    }
    loading = false;
    notifyListeners();
  }

  /// A chapter of a reading list, opened: its work, the chapter as the
  /// reader's volume, and the page to start at.
  Future<(Work, int, int)> openListed(ListItem item) async {
    final from = source.workOf(item);
    final work = await open(_known[from.key] ?? from);
    final volume = work.volumes.indexWhere((v) => v.chapter == item.chapter);
    if (volume < 0) {
      throw const DepotFault('not_found', 'the chapter is not in its series');
    }
    var page = 1;
    try {
      page = await progress.pageIn(work, volume);
    } catch (_) {
      // From its first page, then.
    }
    return (work, volume, page);
  }

  /// `work` with its volumes, for a source that leaves them out of its
  /// catalogue, and where the person is in it now: asked again at every
  /// opening, as they may have read on since on another device. A failure
  /// to read the volumes goes up; one to read the position keeps the one
  /// known, or leaves the work at its start.
  Future<Work> open(Work work) async {
    // This opening's turns are taken before it waits on anything, so that
    // whatever is done while it waits is newer than its answers.
    final place = _turn(_placeTurns, work.key);
    final want = _turn(_wantTurns, work.key);
    // The work as last opened, with its volumes, if it was.
    final had = _known[work.key];
    if (had != null && had.volumes.isNotEmpty) work = had;
    final opened = await source.open(work);
    if (!identical(opened, work)) {
      Work now(Work w) => w.key == work.key ? opened : w;
      works = [for (final w in works) now(w)];
      found = switch (found) {
        final some? => [for (final w in some) now(w)],
        null => null,
      };
    }
    _known[opened.key] = opened;
    try {
      final known = await progress.positions(opened);
      // A page turned or an opening begun since knows better.
      if (place == _placeTurns[work.key]) {
        _positions[work.key] = [
          for (final p in _positions[work.key] ?? const <Position>[])
            if (!known.any((k) => k.device == p.device)) p,
          ...known,
        ];
      }
    } catch (_) {
      // Read from the start, and the place is kept from there.
    }
    try {
      final wanted = await source.wants(opened);
      // A choice made or an opening begun since knows better.
      if (want == _wantTurns[work.key]) {
        switch (wanted) {
          case final wanted?:
            _wanted[opened.key] = wanted;
          case null:
            _wanted.remove(opened.key);
        }
      }
    } catch (_) {
      // Not known: a work's page offers no choice it cannot show, unless
      // a later opening or choice knows.
      if (want == _wantTurns[work.key]) _wanted.remove(opened.key);
    }
    notifyListeners();
    return opened;
  }

  /// The reader is left: what it read is written now, and what could not
  /// be written before is tried again.
  Future<void> leave() async {
    await progress.flush();
    notifyListeners();
  }

  /// Why where the person stopped in `work` is not kept, if it is not.
  Object? unwritten(Work work) => progress.unwrittenIn(work);

  void showCollection(List<String> path) {
    collection = path;
    notifyListeners();
  }

  /// How long typing rests before a source that searches itself is asked.
  static const searchAfter = Duration(milliseconds: 400);

  /// What the source found for the query, once it answers; why not, in
  /// words, if it does not.
  List<Work>? found;
  bool searching = false;
  String? searchError;
  Timer? _searchTimer;
  int _searches = 0;

  /// Whether the shelf shows what the source found rather than a shelf.
  bool get showsFound => source.keepsShelves && query.trim().isNotEmpty;

  /// Narrows the works to `words`: here, for the sample; by the source,
  /// once typing rests, for one that searches itself.
  ///
  /// The field calls this at every change of its value, the cursor's and
  /// the selection's included: words that say what was said before change
  /// nothing, and ask nothing again.
  void search(String words) {
    if (words.trim() == query.trim()) {
      query = words;
      return;
    }
    query = words;
    if (!source.keepsShelves) {
      notifyListeners();
      return;
    }
    _searchTimer?.cancel();
    final mine = ++_searches;
    found = null;
    searchError = null;
    // The library takes at most so many characters; the rest would not
    // narrow a name much further.
    final asked = String.fromCharCodes(words.trim().runes.take(maxQuery));
    searching = asked.isNotEmpty;
    notifyListeners();
    if (asked.isEmpty) return;
    _searchTimer = Timer(searchAfter, () async {
      try {
        final works = await source.search(asked);
        if (mine != _searches) return;
        final learned = await _learn(works);
        if (mine != _searches) return;
        found = learned;
      } catch (e) {
        if (mine != _searches) return;
        searchError = libraryTrouble(e);
      }
      searching = false;
      notifyListeners();
    });
  }

  @override
  void dispose() {
    _searchTimer?.cancel();
    super.dispose();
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
    if (source.keepsShelves) return showsFound ? found ?? const [] : works;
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

  /// The positions in `work` a reader can open: one in a volume the work
  /// does not have (yet) is not offered.
  Iterable<Position> _openable(Work work) =>
      (_positions[work.key] ?? const <Position>[]).where(
        (p) => p.volume >= 0 && p.volume < work.volumes.length,
      );

  /// This device's position in `work`, if it has read it.
  Position? here(Work work) =>
      _openable(work).where((p) => p.device == progress.device).firstOrNull;

  /// The latest position of another device in `work`, when it is later than
  /// this device's: where the person may want to go on from.
  Position? elsewhere(Work work) {
    final mine = here(work);
    Position? best;
    for (final p in _openable(work)) {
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
    for (final w in {for (final w in works) w.key: w, ..._known}.values) {
      Position? last;
      for (final p in _openable(w)) {
        if (last == null || p.at.isAfter(last.at)) last = p;
      }
      if (last != null) all.add((w, last));
    }
    all.sort((a, b) => b.$2.at.compareTo(a.$2.at));
    return all;
  }

  /// Records that this device is at `page` of volume `volume` of `work`;
  /// `through`, that the volume's last page is on the screen.
  Future<void> remember(
    Work work,
    int volume,
    int page, {
    bool through = false,
  }) async {
    _turn(_placeTurns, work.key);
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
    await progress.save(work, at, through: through);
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
