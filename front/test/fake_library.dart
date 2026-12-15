// A LinkClient that answers as the bridge of app `pub-library` would, from
// a few series held here, and keeps what it was asked.

import 'dart:async';
import 'dart:typed_data';

import 'package:cbor/cbor.dart';
import 'package:kuri_link/kuri_link.dart';

import 'fake_client.dart' show Asked, FakeStream;

/// A PNG of one transparent pixel: a page whose bytes decode.
final onePixel = Uint8List.fromList([
  0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, //
  0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01,
  0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00,
  0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x00, 0x01, 0x00, 0x00,
  0x05, 0x00, 0x01, 0x0d, 0x0a, 0x2d, 0xb4, 0x00, 0x00, 0x00, 0x00, 0x49,
  0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
]);

/// The fault a bridge sends: kuri-pub's `code: detail`.
LinkError fault(String code, [String detail = 'said by the test']) =>
    LinkError(fault: FaultCode.app, message: '$code: $detail');

Map<String, Object> chapter(
  int id,
  int pages, {
  String title = '',
  String format = 'images',
}) => {'id': id, 'title': title, 'pages': pages, 'format': format};

class FakeLibrary implements LinkClient {
  FakeLibrary({
    this.libraries = const [
      {'id': 1, 'name': 'Comics'},
      {'id': 2, 'name': 'Scans'},
    ],
    List<Map<String, Object>>? series,
    this.perPage = 2,
    Map<int, List<Map<String, Object>>>? volumes,
    Map<int, int>? continueAt,
    Map<int, int>? progress,
    List<int>? wanted,
    this.collections = const [
      {'id': 7, 'title': 'Classics', 'count': 2},
    ],
    this.inCollection = const {
      7: [10, 20],
    },
    this.readingLists = const [
      {'id': 30, 'title': 'Start here', 'count': 2},
      {'id': 31, 'title': 'Later', 'count': 0},
      {'id': 32, 'title': 'Much later', 'count': 0},
    ],
    this.listItems = const {
      30: [
        {
          'chapter': 1001,
          'series': 10,
          'series_name': 'Akira',
          'title': 'Two',
          'pages': 3,
          'format': 'images',
        },
        {
          'chapter': 1101,
          'series': 11,
          'series_name': 'Bone',
          'title': '',
          'pages': 9,
          'format': 'epub',
        },
      ],
    },
  }) : wanted = wanted ?? [11],
       series =
           series ??
           [
             {
               'id': 10,
               'name': 'Akira',
               'library': 1,
               'pages': 6,
               'format': 'images',
             },
             {
               'id': 11,
               'name': 'Bone',
               'library': 1,
               'pages': 4,
               'format': 'images',
             },
             {
               'id': 20,
               'name': 'Codex',
               'library': 2,
               'pages': 3,
               'format': 'pdf',
             },
           ],
       volumes =
           volumes ??
           {
             10: [
               {
                 'id': 100,
                 'name': '1',
                 'chapters': [
                   chapter(1000, 3, title: 'One'),
                   chapter(1001, 3, title: 'Two'),
                 ],
               },
             ],
             11: [
               {
                 'id': 110,
                 'name': '',
                 'chapters': [
                   chapter(1100, 4),
                   chapter(1101, 9, format: 'epub'),
                 ],
               },
             ],
             20: [
               {
                 'id': 200,
                 'name': '',
                 'chapters': [chapter(2000, 3, format: 'pdf')],
               },
             ],
           },
       continueAt = continueAt ?? {10: 1001},
       progress = progress ?? {1001: 1};

  final List<Map<String, Object>> libraries;

  /// The series the person wants to read, in the order put there.
  final List<int> wanted;
  final List<Map<String, Object>> collections;

  /// Collection → its series.
  final Map<int, List<int>> inCollection;
  final List<Map<String, Object>> readingLists;

  /// Reading list → its chapters.
  final Map<int, List<Map<String, Object>>> listItems;
  final List<Map<String, Object>> series;
  final int perPage;
  final Map<int, List<Map<String, Object>>> volumes;

  /// Series → the chapter `continue` answers; the first chapter if unsaid.
  final Map<int, int> continueAt;

  /// Chapter → its page, as `progress` answers and `set_progress` keeps.
  final Map<int, int> progress;

  /// Method → the error it answers with instead.
  final Map<String, Object> fails = {};

  final List<Asked> asked = [];

  /// When set, a page is sent only once it completes.
  Completer<void>? holdPages;

  /// Method → what its answer waits for.
  final Map<String, Completer<void>> holds = {};

  /// Methods whose answer is made as they are asked, before any hold: so
  /// an answer held is the one true when it was asked.
  final Set<String> answerEarly = {};

  List<Asked> of(String method) => [
    for (final a in asked)
      if (a.method == method) a,
  ];

  Map<String, Object> _chapter(int id) {
    for (final vs in volumes.values) {
      for (final v in vs) {
        for (final c in (v['chapters'] as List).cast<Map<String, Object>>()) {
          if (c['id'] == id) return c;
        }
      }
    }
    throw fault('not_found', 'no chapter $id');
  }

  /// Page `args['page']` of `all`, [perPage] to a page.
  Map<String, Object> _paged(List<Object> all, Map args) {
    final page = (args['page'] as int?) ?? 1;
    final from = (page - 1) * perPage;
    final to = from + perPage < all.length ? from + perPage : all.length;
    return {
      'items': from < all.length ? all.sublist(from, to) : const [],
      'more': to < all.length,
    };
  }

  Object? _answer(String method, Map args) {
    switch (method) {
      case 'libraries':
        return libraries;
      case 'series':
        final library = args['library'] as int?;
        final collection = args['collection'] as int?;
        return _paged([
          for (final s in series)
            if ((library == null || s['library'] == library) &&
                (collection == null ||
                    (inCollection[collection] ?? const []).contains(s['id'])))
              s,
        ], args);
      case 'search':
        final query = (args['query'] as String).trim().toLowerCase();
        if (query.isEmpty || query.length > 200) throw fault('bad_range');
        return [
          for (final s in series)
            if ((s['name'] as String).toLowerCase().contains(query))
              {
                'id': s['id']!,
                'name': s['name']!,
                'library': s['library']!,
                'format': s['format']!,
              },
        ];
      case 'want_to_read':
        return _paged([
          for (final id in wanted) series.firstWhere((s) => s['id'] == id),
        ], args);
      case 'want':
        final id = args['series'] as int;
        wanted.remove(id);
        if (args['want'] as bool) wanted.add(id);
        return null;
      case 'wanted':
        final id = args['series'] as int;
        if (!series.any((s) => s['id'] == id)) throw fault('not_found');
        return wanted.contains(id);
      case 'collections':
        return collections;
      case 'reading_lists':
        return _paged(readingLists, args);
      case 'reading_list':
        final items = listItems[args['list']];
        if (items == null) throw fault('not_found');
        return items;
      case 'volumes':
        final vs = volumes[args['series']];
        if (vs == null) throw fault('not_found');
        return vs;
      case 'progress':
        final c = args['chapter'] as int;
        _chapter(c);
        return {'chapter': c, 'page': progress[c] ?? 0};
      case 'set_progress':
        final c = args['chapter'] as int;
        final at = args['page'] as int;
        if (at < 0 || at > (_chapter(c)['pages'] as int)) {
          throw fault('bad_range');
        }
        progress[c] = args['page'] as int;
        return null;
      case 'continue':
        final s = args['series'] as int;
        final vs = volumes[s];
        if (vs == null) throw fault('not_found');
        final first = (vs.first['chapters'] as List).first as Map;
        return _chapter(continueAt[s] ?? first['id'] as int);
    }
    throw LinkError(fault: FaultCode.methodNotFound, message: method);
  }

  @override
  Future<Uint8List> call({
    required String method,
    required List<int> argsCbor,
  }) async {
    final args = cbor.decode(argsCbor).toObject() as Map;
    asked.add(Asked(method, args));
    final early = answerEarly.contains(method) ? _answer(method, args) : null;
    await holds[method]?.future;
    final fails = this.fails[method];
    if (fails != null) throw fails;
    final answer = early ?? _answer(method, args);
    return Uint8List.fromList(cbor.encode(CborValue(answer)));
  }

  @override
  Future<LinkStream> open({
    required String method,
    required List<int> argsCbor,
  }) async {
    final args = cbor.decode(argsCbor).toObject() as Map;
    asked.add(Asked(method, args));
    await holdPages?.future;
    final fails = this.fails[method];
    if (fails != null) throw fails;
    if (method != 'page') {
      throw LinkError(fault: FaultCode.methodNotFound, message: method);
    }
    final c = _chapter(args['chapter'] as int);
    if ((args['page'] as int) >= (c['pages'] as int)) throw fault('bad_range');
    return FakeStream(onePixel, chunk: 16);
  }

  @override
  dynamic noSuchMethod(Invocation invocation) =>
      throw UnimplementedError('${invocation.memberName}');
}
