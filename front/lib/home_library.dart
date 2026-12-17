// The home's library as the library tab reads it: its series as works, a
// series' chapters as the reader's volumes, pages fetched as they are
// needed and a little ahead, and where the person is kept by the library
// itself (docs/library.md).

import 'dart:async';
import 'dart:typed_data';

import 'package:flutter/material.dart';

import 'library.dart';
import 'library_client.dart';
import 'wabisabi/theme/type_scale.dart';
import 'wabisabi/theme/wab_colors.dart';
import 'wabisabi/theme/wab_theme.dart';
import 'wabisabi/tokens/spacing.dart';

/// The works of the home's library: a series is a work, and each of its
/// chapters is a volume of the reader. Its shelves are the library's own:
/// what the person wants to read, the collections, and the reading lists.
class HomeLibrary extends LibrarySource {
  HomeLibrary(this.client, {this.perPage = 50, this.kept = 24});

  final LibraryClient client;

  /// How many series one page of the catalogue holds.
  final int perPage;

  /// How many pages are kept fetched: those shown, those ahead, and a few
  /// read just before.
  final int kept;

  /// The most pages of reading lists read for the shelves.
  static const listPages = 20;

  /// Pages fetched or being fetched, the latest asked for last.
  final _pages = <(int, int), Future<Uint8List>>{};

  static Work _work(int id, String name) =>
      Work(key: 'series $id', series: id, title: name, volumes: const []);

  @override
  Future<({List<Work> works, bool more})> catalogue({
    int page = 1,
    LibraryShelf? on,
  }) async {
    final series = switch (on?.kind) {
      null => await client.series(page: page, perPage: perPage),
      ShelfKind.collection => await client.series(
        collection: on!.id,
        page: page,
        perPage: perPage,
      ),
      ShelfKind.wanted => await client.wantToRead(page: page, perPage: perPage),
      ShelfKind.readingList => throw ArgumentError('a list holds chapters'),
    };
    return (
      works: [for (final s in series.items) _work(s.id, s.name)],
      more: series.more,
    );
  }

  @override
  bool get keepsShelves => true;

  @override
  Future<List<Work>> search(String words) async => [
    for (final s in await client.search(words)) _work(s.id, s.name),
  ];

  @override
  Future<List<LibraryShelf>> shelves() async {
    final collections = await client.collections();
    final lists = <ReadingList>[];
    for (var page = 1; page <= listPages; page++) {
      final some = await client.readingLists(page: page);
      lists.addAll(some.items);
      if (!some.more) break;
    }
    return [
      const LibraryShelf(ShelfKind.wanted, 'Want to read'),
      for (final c in collections)
        LibraryShelf(ShelfKind.collection, c.title, id: c.id, count: c.count),
      for (final l in lists)
        LibraryShelf(ShelfKind.readingList, l.title, id: l.id, count: l.count),
    ];
  }

  @override
  Future<List<ListItem>> listed(LibraryShelf list) =>
      client.readingList(list.id);

  @override
  Work workOf(ListItem item) => _work(item.series, item.seriesName);

  @override
  Future<bool?> wants(Work work) async {
    final series = work.series;
    return series == null ? null : client.wanted(series);
  }

  @override
  Future<void> want(Work work, bool on) async {
    final series = work.series;
    if (series == null) return;
    await client.want(series, on);
  }

  @override
  Future<Work> open(Work work) async {
    final series = work.series;
    if (series == null || work.volumes.isNotEmpty) return work;
    final volumes = await client.volumes(series);
    var n = 0;
    return work.withVolumes([
      for (final v in volumes)
        for (final c in v.chapters)
          Volume(
            name: '',
            version: '',
            label: chapterLabel(v.name, c.title, n++),
            pages: c.pages,
            chapter: c.id,
            format: c.format,
          ),
    ]);
  }

  /// What a chapter is called: its volume's name and its own title, as
  /// far as it has them; its place in the series if it has neither.
  static String chapterLabel(String volume, String title, int n) {
    final said = [if (volume.isNotEmpty) volume, if (title.isNotEmpty) title];
    return said.isEmpty ? '${n + 1}' : said.join(' · ');
  }

  /// The image of page `page` (from 0) of `chapter`: fetched once, and kept
  /// among the last [kept] asked for. One that failed is asked again next
  /// time.
  Future<Uint8List> fetch(int chapter, int page) {
    final key = (chapter, page);
    final had = _pages.remove(key);
    if (had != null) return _pages[key] = had;
    final image = client.page(chapter, page);
    _pages[key] = image;
    image.catchError((Object _) {
      if (identical(_pages[key], image)) _pages.remove(key);
      return Uint8List(0);
    });
    while (_pages.length > kept) {
      _pages.remove(_pages.keys.first);
    }
    return image;
  }

  @override
  Widget page(Work work, Volume volume, int page, {bool thumb = false}) {
    final chapter = volume.chapter;
    // A thumbnail is the board too: the library has no small image of a
    // page, and only the reader fetches whole ones.
    if (thumb || chapter == null || !volume.readable) {
      return TitleCover(work: work);
    }
    return FetchedPage(image: fetch(chapter, page - 1));
  }

  /// No picture of a series comes from the library yet: its title stands
  /// for it.
  @override
  Widget cover(Work work) => TitleCover(work: work);

  @override
  void prefetch(Work work, Volume volume, int page) {
    final chapter = volume.chapter;
    if (chapter == null || !volume.readable) return;
    if (page < 1 || page > volume.pages) return;
    fetch(chapter, page - 1).ignore();
  }
}

/// Where the person is, as the library keeps it: asked for when a work is
/// opened, at the chapter the library says they read next; and written
/// back once the turning stops, not at every page.
class PersonProgress extends ProgressStore {
  PersonProgress(
    this.client, {
    this.every = const Duration(seconds: 3),
    DateTime Function()? now,
  }) : _now = now ?? DateTime.now;

  final LibraryClient client;

  /// How long the pages must rest before where they rest is written.
  final Duration every;
  final DateTime Function() _now;

  @override
  String get device => 'You';

  Progress? _pending;

  Timer? _timer;

  /// The last place given for each chapter: an earlier one, still to be
  /// written or tried again, is not, since this one takes its turn.
  final _given = <int, Progress>{};

  /// Places whose write failed, by chapter, and why: tried again at each
  /// [flush] until written, or until a later place in the chapter takes
  /// theirs.
  final _unwritten = <int, (Progress, Object)>{};

  /// The writes, one at a time and in the order given: a later place is
  /// never overtaken by an earlier one, and [flush] waits for them all.
  Future<void> _writes = Future.value();

  @override
  Object? unwrittenIn(Work work) {
    for (final v in work.volumes) {
      if (_unwritten[v.chapter] case (_, final why)) return why;
    }
    return null;
  }

  @override
  Future<int> pageIn(Work work, int volume) async {
    final v = work.volumes[volume];
    final chapter = v.chapter;
    if (chapter == null) return 1;
    final at = await client.progress(chapter);
    // A chapter read through opens at its start again.
    return at.page >= v.pages ? 1 : at.page + 1;
  }

  @override
  Future<List<Position>> positions(Work work) async {
    final series = work.series;
    if (series == null || work.volumes.isEmpty) return const [];
    final next = await client.continueAt(series);
    final volume = work.volumes.indexWhere((v) => v.chapter == next.id);
    if (volume < 0) return const [];
    final at = await client.progress(next.id);
    final pages = work.volumes[volume].pages;
    return [
      Position(
        device: device,
        volume: volume,
        // A chapter read through opens at its start again.
        page: at.page >= pages ? 1 : at.page + 1,
        at: _now(),
      ),
    ];
  }

  /// The chapters read through since the reader opened them: turning back
  /// in one does not take that back.
  final _through = <int>{};

  @override
  Future<void> save(Work work, Position at, {bool through = false}) async {
    if (at.volume < 0 || at.volume >= work.volumes.length) return;
    // A chapter not read here is not said to be read.
    final volume = work.volumes[at.volume];
    final chapter = volume.chapter;
    if (chapter == null || !volume.readable) return;
    // The library counts pages read: a chapter's number of pages is read
    // through, and only that.
    if (through) _through.add(chapter);
    final next = Progress(
      chapter,
      _through.contains(chapter)
          ? volume.pages
          : (at.page - 1).clamp(0, volume.pages),
    );
    final before = _pending;
    _pending = next;
    _given[chapter] = next;
    _unwritten.remove(chapter);
    _timer?.cancel();
    _timer = Timer(every, () => unawaited(flush()));
    // A chapter left behind is written at once, where it was left: the
    // next one's place would take its turn.
    if (before != null && before.chapter != chapter) await _write(before);
  }

  @override
  Future<void> flush() async {
    _timer?.cancel();
    _timer = null;
    final at = _pending;
    _pending = null;
    // Those that failed before this flush; one failing now waits for the
    // next.
    final before = [for (final (again, _) in _unwritten.values) again];
    if (at != null) unawaited(_write(at));
    for (final again in before) {
      unawaited(_write(again, again: true));
    }
    // A write the timer began is waited for too.
    await _writes;
  }

  Future<void> _write(Progress at, {bool again = false}) =>
      _writes = _writes.then((_) => _send(at, again: again));

  Future<void> _send(Progress at, {bool again = false}) async {
    // A place given since, of the same chapter, has taken its turn.
    if (_given[at.chapter] != at) return;
    // A try again that an earlier one, queued before it, has written.
    if (again && _unwritten[at.chapter]?.$1 != at) return;
    try {
      await client.setProgress(at);
      _unwritten.remove(at.chapter);
    } catch (e) {
      // Unless a place given while it was on its way takes its turn.
      if (_given[at.chapter] == at) _unwritten[at.chapter] = (at, e);
    }
  }
}

/// A page being fetched, then shown: a wheel while it comes, the reason in
/// words if it does not. A page slow to come says why it may be: the first
/// page of a volume waits for the home to fetch the whole of it from the
/// library, which for a large scan takes a while.
class FetchedPage extends StatefulWidget {
  const FetchedPage({super.key, required this.image});

  final Future<Uint8List> image;

  /// How long a page is waited for before the wait is explained: past the
  /// few seconds any page of a volume already fetched takes, so that such a
  /// page never shows it, and early in the half minute a large scan's first
  /// page can take.
  static const slow = Duration(seconds: 4);

  /// How long before the wait is said to be longer than it should be: well
  /// past the longest a first page has been seen to take.
  static const long = Duration(seconds: 60);

  static const slowNote =
      'Fetching this volume from the home\'s library. The first page of a '
      'large scan can take a while.';
  static const longNote =
      'Still fetching after a minute. You can go back and try again in a '
      'while.';

  @override
  State<FetchedPage> createState() => _FetchedPageState();
}

/// How far a wait has gone.
enum _Wait { short, slow, long }

class _FetchedPageState extends State<FetchedPage> {
  var _wait = _Wait.short;
  Timer? _timer;

  @override
  void initState() {
    super.initState();
    _watch();
  }

  @override
  void didUpdateWidget(FetchedPage old) {
    super.didUpdateWidget(old);
    // Another image is another wait, from its start.
    if (!identical(old.image, widget.image)) _watch();
  }

  @override
  void dispose() {
    _timer?.cancel();
    super.dispose();
  }

  /// Times the wait for the image shown now, until it comes or fails.
  void _watch() {
    _timer?.cancel();
    _wait = _Wait.short;
    final image = widget.image;
    _timer = Timer(FetchedPage.slow, () {
      setState(() => _wait = _Wait.slow);
      _timer = Timer(FetchedPage.long - FetchedPage.slow, () {
        setState(() => _wait = _Wait.long);
      });
    });
    image.then<void>((_) => _came(image), onError: (Object _) => _came(image));
  }

  void _came(Future<Uint8List> image) {
    if (mounted && identical(image, widget.image)) _timer?.cancel();
  }

  @override
  Widget build(BuildContext context) => FutureBuilder<Uint8List>(
    future: widget.image,
    builder: (context, got) {
      if (got.hasData) {
        return Image.memory(
          got.data!,
          fit: BoxFit.contain,
          gaplessPlayback: true,
          errorBuilder: (context, _, _) =>
              const _PageNote('This page\'s image cannot be shown here.'),
        );
      }
      // An image fetched again is the same page's, the reader keeping a
      // place for each page: the one shown stays, and no wait is said. A
      // page asked again after it failed is waited for again, wheel and all.
      if (got.hasError && got.connectionState == ConnectionState.done) {
        return _PageNote(libraryTrouble(got.error!));
      }
      return AspectRatio(
        aspectRatio: 0.68,
        // The wheel stays at the middle whether or not the wait is said
        // beneath it.
        child: Column(
          children: [
            const Spacer(),
            const CircularProgressIndicator(),
            Expanded(
              child: _wait == _Wait.short
                  ? const SizedBox.shrink()
                  : _waitNote(context),
            ),
          ],
        ),
      );
    },
  );

  Widget _waitNote(BuildContext context) {
    final wab = WabTheme.of(context);
    return Align(
      alignment: Alignment.topCenter,
      child: Padding(
        padding: WAB_PADDING_ALL,
        child: Semantics(
          liveRegion: true,
          child: Text(
            [
              FetchedPage.slowNote,
              if (_wait == _Wait.long) FetchedPage.longNote,
            ].join(' '),
            key: const ValueKey('page wait'),
            textAlign: TextAlign.center,
            style: Theme.of(context).textTheme.bodySmall?.copyWith(
              fontSize: WabType.gloss,
              color: wab.hintColor,
            ),
          ),
        ),
      ),
    );
  }
}

class _PageNote extends StatelessWidget {
  const _PageNote(this.text);
  final String text;

  @override
  Widget build(BuildContext context) => AspectRatio(
    aspectRatio: 0.68,
    child: Center(
      child: Padding(
        padding: const EdgeInsets.all(16),
        child: Text(
          text,
          textAlign: TextAlign.center,
          style: TextStyle(color: WabColors.of(context).hintColor),
        ),
      ),
    ),
  );
}

/// A board in a colour of the title's own, with the title on it.
class TitleCover extends StatelessWidget {
  const TitleCover({super.key, required this.work});

  final Work work;

  @override
  Widget build(BuildContext context) {
    final wab = WabColors.of(context);
    final boards = [
      wab.accentColor,
      wab.woodyColor,
      wab.progressColor,
      wab.sealColor,
    ];
    return AspectRatio(
      aspectRatio: 0.68,
      child: ColoredBox(
        color: boards[work.title.hashCode.abs() % boards.length],
        child: Padding(
          padding: const EdgeInsets.all(12),
          child: Center(
            child: Text(
              work.title,
              textAlign: TextAlign.center,
              maxLines: 6,
              overflow: TextOverflow.ellipsis,
              style: Theme.of(
                context,
              ).textTheme.titleMedium?.copyWith(color: wab.paperWhite),
            ),
          ),
        ),
      ),
    );
  }
}
