// pub's library as the front end sees it: the calls and the stream of app
// `pub-library` (docs/library.md), spoken in CBOR over Kuri Link. Every
// answer is the caller's person's: what they may read, and where they are.

import 'dart:typed_data';

import 'package:cbor/cbor.dart';
import 'package:kuri_link/kuri_link.dart';

import 'depot.dart' show DepotFault, cborInt;

/// Kuri Link's name for the library's application (`kuri_pub::library::APP`).
const libraryApp = 'pub-library';

/// The longest text `search` takes, in characters.
const maxQuery = 200;

/// How a chapter's files are read. A format this front does not know reads
/// as [other].
enum Format {
  images,
  pdf,
  epub,
  other;

  static Format parse(Object? v) => switch (v) {
    'images' => images,
    'pdf' => pdf,
    'epub' => epub,
    _ => other,
  };

  /// Whether the reader shows it: pages as images.
  bool get readable => this == images || this == pdf;
}

/// A library the person may read.
class ShelfLibrary {
  const ShelfLibrary(this.id, this.name);
  final int id;
  final String name;
}

/// A series: one work, in one or more volumes.
class Series {
  const Series({
    required this.id,
    required this.name,
    required this.library,
    required this.pages,
    required this.format,
  });

  final int id;
  final String name;

  /// The library it is in.
  final int library;

  /// Pages in all its volumes.
  final int pages;
  final Format format;
}

/// One page of the series, and whether a next page has more.
class SeriesPage {
  const SeriesPage(this.items, this.more);
  final List<Series> items;
  final bool more;
}

/// A chapter: the unit that is read. A page of it is `0..pages`.
class Chapter {
  const Chapter({
    required this.id,
    required this.title,
    required this.pages,
    required this.format,
  });

  final int id;

  /// Empty if it has no title of its own.
  final String title;
  final int pages;
  final Format format;

  static Chapter of(Object? v) {
    final m = v as Map;
    return Chapter(
      id: cborInt(m['id']),
      title: m['title'] as String,
      pages: cborInt(m['pages']),
      format: Format.parse(m['format']),
    );
  }
}

/// A volume of a series, with its chapters in reading order.
class SeriesVolume {
  const SeriesVolume(this.id, this.name, this.chapters);
  final int id;

  /// Empty for the files of a series that are in no volume.
  final String name;
  final List<Chapter> chapters;
}

/// A collection of series, with how many it holds.
class SeriesCollection {
  const SeriesCollection(this.id, this.title, this.count);
  final int id;
  final String title;
  final int count;
}

/// A reading list: chapters of any series, in an order of its own.
class ReadingList {
  const ReadingList(this.id, this.title, this.count);
  final int id;
  final String title;

  /// How many chapters it holds.
  final int count;
}

/// One page of reading lists, and whether a next page has more.
class ReadingListPage {
  const ReadingListPage(this.items, this.more);
  final List<ReadingList> items;
  final bool more;
}

/// A chapter on a reading list, with what opening it needs.
class ListItem {
  const ListItem({
    required this.chapter,
    required this.series,
    required this.seriesName,
    required this.title,
    required this.pages,
    required this.format,
  });

  final int chapter;
  final int series;
  final String seriesName;
  final String title;
  final int pages;
  final Format format;
}

/// Where the person is in a chapter: the page, from 0; the chapter's number
/// of pages once they have read it through.
class Progress {
  const Progress(this.chapter, this.page);
  final int chapter;
  final int page;

  @override
  bool operator ==(Object other) =>
      other is Progress && other.chapter == chapter && other.page == page;

  @override
  int get hashCode => Object.hash(chapter, page);

  @override
  String toString() => 'chapter $chapter, page $page';
}

/// The library, opened through Kuri Link as app [libraryApp].
///
/// Its refusals are kuri-pub's [DepotFault]s: `no_person` for a device
/// paired for no one, `not_found` for a book that is not there or not the
/// person's, `bad_range` for a page past a chapter's end.
class LibraryClient {
  LibraryClient(LinkClient client) : _reach = (() async => client);

  /// A client that reaches the library at its first request, and again at
  /// the next if reaching it failed.
  LibraryClient.reaching(Future<LinkClient> Function() reach) : _reach = reach;

  final Future<LinkClient> Function() _reach;
  Future<LinkClient>? _client;

  Future<LinkClient> get _link => _client ??= _reach().catchError((Object e) {
    _client = null;
    throw e;
  });

  Future<Object?> _call(String method, Map<String, Object?> args) async {
    args.removeWhere((_, v) => v == null);
    final client = await _link;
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

  Future<List<ShelfLibrary>> libraries() async {
    final r = await _call('libraries', {}) as List;
    return [
      for (final l in r.cast<Map>())
        ShelfLibrary(cborInt(l['id']), l['name'] as String),
    ];
  }

  /// Page `page` (from 1) of the series in `library`, or in `collection`,
  /// or in every library the person may read; `perPage` of them, or the
  /// bridge's default.
  Future<SeriesPage> series({
    int? library,
    int? collection,
    int? page,
    int? perPage,
  }) async => _seriesPage(
    await _call('series', {
      'library': library,
      'collection': collection,
      'page': page,
      'per_page': perPage,
    }),
  );

  static SeriesPage _seriesPage(Object? reply) {
    final r = reply as Map;
    return SeriesPage([
      for (final s in (r['items'] as List).cast<Map>())
        Series(
          id: cborInt(s['id']),
          name: s['name'] as String,
          library: cborInt(s['library']),
          // A series found by a search says nothing of its pages.
          pages: s['pages'] == null ? 0 : cborInt(s['pages']),
          format: Format.parse(s['format']),
        ),
    ], r['more'] as bool);
  }

  /// The series whose names hold `query`: at most [maxQuery] characters,
  /// and not only spaces.
  Future<List<Series>> search(String query) async {
    final r = await _call('search', {'query': query}) as List;
    return _seriesPage({'items': r, 'more': false}).items;
  }

  /// Page `page` (from 1) of the series the person wants to read.
  Future<SeriesPage> wantToRead({int? page, int? perPage}) async => _seriesPage(
    await _call('want_to_read', {'page': page, 'per_page': perPage}),
  );

  /// Puts `series` on what the person wants to read, or takes it off.
  Future<void> want(int series, bool want) =>
      _call('want', {'series': series, 'want': want});

  /// Whether `series` is on what the person wants to read.
  Future<bool> wanted(int series) async =>
      await _call('wanted', {'series': series}) as bool;

  /// The collections the person may see.
  Future<List<SeriesCollection>> collections() async {
    final r = await _call('collections', {}) as List;
    return [
      for (final c in r.cast<Map>())
        SeriesCollection(
          cborInt(c['id']),
          c['title'] as String,
          cborInt(c['count']),
        ),
    ];
  }

  /// Page `page` (from 1) of the person's reading lists.
  Future<ReadingListPage> readingLists({int? page, int? perPage}) async {
    final r =
        await _call('reading_lists', {'page': page, 'per_page': perPage})
            as Map;
    return ReadingListPage([
      for (final l in (r['items'] as List).cast<Map>())
        ReadingList(
          cborInt(l['id']),
          l['title'] as String,
          cborInt(l['count']),
        ),
    ], r['more'] as bool);
  }

  /// A reading list's chapters, in its order.
  Future<List<ListItem>> readingList(int list) async {
    final r = await _call('reading_list', {'list': list}) as List;
    return [
      for (final i in r.cast<Map>())
        ListItem(
          chapter: cborInt(i['chapter']),
          series: cborInt(i['series']),
          seriesName: i['series_name'] as String,
          title: i['title'] as String,
          pages: cborInt(i['pages']),
          format: Format.parse(i['format']),
        ),
    ];
  }

  Future<List<SeriesVolume>> volumes(int series) async {
    final r = await _call('volumes', {'series': series}) as List;
    return [
      for (final v in r.cast<Map>())
        SeriesVolume(cborInt(v['id']), v['name'] as String, [
          for (final c in v['chapters'] as List) Chapter.of(c),
        ]),
    ];
  }

  Future<Progress> progress(int chapter) async {
    final r = await _call('progress', {'chapter': chapter}) as Map;
    return Progress(cborInt(r['chapter']), cborInt(r['page']));
  }

  Future<void> setProgress(Progress at) =>
      _call('set_progress', {'chapter': at.chapter, 'page': at.page});

  /// The chapter of `series` the person reads next.
  Future<Chapter> continueAt(int series) async =>
      Chapter.of(await _call('continue', {'series': series}));

  /// Page `page` (from 0) of `chapter`: the image's bytes, a JPEG, PNG,
  /// WebP or GIF as its first bytes say.
  Future<Uint8List> page(int chapter, int page) async {
    final client = await _link;
    final LinkStream s;
    try {
      s = await client.open(
        method: 'page',
        argsCbor: cbor.encode(CborValue({'chapter': chapter, 'page': page})),
      );
    } on LinkError catch (e) {
      if (e.fault == FaultCode.app) throw DepotFault.parse(e.message);
      rethrow;
    }
    final image = BytesBuilder(copy: false);
    try {
      // Nothing goes the other way: this side is done at once. The page
      // comes whether or not the end of this side reaches the bridge.
      try {
        await s.finish();
      } catch (_) {}
      while (true) {
        final part = await s.read(max: 1 << 18);
        if (part.isEmpty) break;
        image.add(part);
      }
    } finally {
      // Freed at once, not when the garbage collector finalizes the handle.
      s.dispose();
    }
    // A refusal is a fault on the open: a stream with nothing on it broke.
    if (image.isEmpty) throw StateError('page $page of $chapter came empty');
    return image.takeBytes();
  }
}

/// What to tell a person when the library refused or failed them, in words
/// rather than the wire's code.
String libraryTrouble(Object e) {
  if (e is DepotFault) {
    switch (e.code) {
      case 'no_person':
        return 'This device isn\'t paired for a person yet. Ask whoever '
            'keeps the home to pair it for you.';
      case 'not_found':
        return 'Not found, or not yours to read.';
    }
  }
  if (e is LinkError && e.fault == FaultCode.denied) {
    return 'This page\'s pairing does not include the library.';
  }
  return 'The library can\'t be reached right now.';
}
