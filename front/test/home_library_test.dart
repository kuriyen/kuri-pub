// The home's library on the library tab and in the reader, against a bridge
// of app `pub-library` made up in the test: the shelf a page at a time, a
// series opened where the person goes on, pages fetched and fetched ahead,
// where the person is written once the pages rest, chapters that are not
// images, and every refusal told in words.

import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kuri_link/kuri_link.dart';
import 'package:kuri_pub_front/home_library.dart';
import 'package:kuri_pub_front/library.dart';
import 'package:kuri_pub_front/library_client.dart';
import 'package:kuri_pub_front/library_view.dart';
import 'package:kuri_pub_front/reader.dart';
import 'package:kuri_pub_front/sample_library.dart';
import 'package:kuri_pub_front/wabisabi/theme/wab_theme.dart';

import 'fake_library.dart';

const wide = Size(1400, 1000);
const phone = Size(400, 800);
const rest = Duration(seconds: 3);

/// Where the person is, as the library keeps it; asked about work `held`,
/// it answers only once [gate] completes, and then with [fails] if set.
class HeldProgress extends PersonProgress {
  HeldProgress(super.client, {super.every, super.now});

  String? held;
  Object? fails;

  /// Whether only the first question about `held` waits.
  bool once = false;
  bool _waited = false;
  final gate = Completer<void>();

  @override
  Future<List<Position>> positions(Work work) async {
    if (work.key == held && !(once && _waited)) {
      _waited = true;
      await gate.future;
      if (fails case final fails?) throw fails;
    }
    return super.positions(work);
  }
}

Library homeOn(FakeLibrary bridge, {HeldProgress? progress}) {
  final client = LibraryClient(bridge);
  return Library(
    HomeLibrary(client, perPage: 2),
    progress ??
        PersonProgress(
          client,
          every: rest,
          now: () => DateTime.utc(2026, 12, 14),
        ),
    now: () => DateTime.utc(2026, 12, 14),
    fallback: (SampleLibrary(), MemoryProgress()),
  );
}

Future<void> show(WidgetTester tester, Widget home, {Size size = wide}) async {
  tester.view.physicalSize = size;
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.reset);
  await tester.pumpWidget(
    MaterialApp(theme: WabTheme.materialTheme(lightTheme: true), home: home),
  );
  await tester.pumpAndSettle();
}

Future<void> shelf(WidgetTester tester, Library library) =>
    show(tester, Scaffold(body: LibraryTab(library: library)));

/// The reader on `title`'s chapter `volume`, at `page`, on a phone.
Future<Work> read(
  WidgetTester tester,
  Library library,
  String title, {
  int volume = 0,
  int page = 1,
  Size size = phone,
}) async {
  await library.load();
  final work = await library.open(
    library.works.firstWhere((w) => w.title == title),
  );
  await show(
    tester,
    Reader(library: library, work: work, volume: volume, page: page),
    size: size,
  );
  return work;
}

List<String> shelved(WidgetTester tester) => [
  for (final c in tester.widgetList<BookCover>(find.byType(BookCover)))
    c.work.title,
];

Finder coverOf(String title) =>
    find.byWidgetPredicate((w) => w is BookCover && w.work.title == title);

List<Object?> argsOf(FakeLibrary bridge, String method) => [
  for (final a in bridge.of(method)) a.args,
];

Finder page(int volume, int page) => find.byKey(ValueKey('page $volume:$page'));

Future<void> key(WidgetTester tester, LogicalKeyboardKey k) async {
  await tester.sendKeyEvent(k);
  await tester.pump();
  await tester.pump(const Duration(milliseconds: 400));
}

void main() {
  testWidgets('the shelf reads the library a page at a time', (tester) async {
    final bridge = FakeLibrary();
    await shelf(tester, homeOn(bridge));
    expect(shelved(tester), ['Akira', 'Bone']);

    await tester.tap(find.text('More'));
    await tester.pumpAndSettle();
    expect(shelved(tester), ['Akira', 'Bone', 'Codex']);
    expect(find.text('More'), findsNothing, reason: 'no more follow');
    expect(argsOf(bridge, 'series'), [
      {'page': 1, 'per_page': 2},
      {'page': 2, 'per_page': 2},
    ]);
    expect(bridge.of('volumes'), isEmpty, reason: 'not before one is opened');
  });

  testWidgets('the shelves are the library\'s own: what the person wants '
      'to read, its collections and its reading lists', (tester) async {
    final bridge = FakeLibrary();
    await shelf(tester, homeOn(bridge));
    Finder row(String title) => find.widgetWithText(ListTile, title);
    for (final title in [
      'All books',
      'Want to read',
      'Classics',
      'Start here',
      'Later',
      'Much later',
    ]) {
      expect(row(title), findsOneWidget, reason: title);
    }
    expect(argsOf(bridge, 'reading_lists'), [
      {'page': 1},
      {'page': 2},
    ], reason: 'every page of them');
    expect(
      find.descendant(of: row('Classics'), matching: find.text('2')),
      findsOneWidget,
      reason: 'how many, as the library counts',
    );

    await tester.tap(coverOf('Akira'));
    await tester.pumpAndSettle();
    await tester.pageBack();
    await tester.pumpAndSettle();
    expect(find.text('Reading'), findsOneWidget);

    await tester.tap(row('Classics'));
    await tester.pumpAndSettle();
    expect(shelved(tester), ['Akira', 'Codex']);
    expect(find.text('Reading'), findsNothing, reason: 'all books only');
    expect(argsOf(bridge, 'series').last, {
      'collection': 7,
      'page': 1,
      'per_page': 2,
    });

    await tester.tap(row('Want to read'));
    await tester.pumpAndSettle();
    expect(shelved(tester), ['Bone']);
    expect(argsOf(bridge, 'want_to_read').last, {'page': 1, 'per_page': 2});

    await tester.tap(row('All books'));
    await tester.pumpAndSettle();
    expect(shelved(tester), ['Akira', 'Bone']);
    expect(
      find.text('Reading'),
      findsOneWidget,
      reason: 'a work opened keeps its place across shelves',
    );
  });

  testWidgets('a work\'s page puts it on what the person wants to read, '
      'and takes it off', (tester) async {
    final bridge = FakeLibrary(wanted: [11, 20, 10]);
    await shelf(tester, homeOn(bridge));
    expect(bridge.of('want_to_read'), isEmpty, reason: 'not the whole list');

    await tester.tap(coverOf('Akira'));
    await tester.pumpAndSettle();
    expect(argsOf(bridge, 'wanted'), [
      {'series': 10},
    ], reason: 'each work\'s own, as it opens');
    await tester.tap(find.text('Wanted'));
    await tester.pumpAndSettle();
    expect(argsOf(bridge, 'want').last, {'series': 10, 'want': false});
    expect(find.text('Want to read'), findsOneWidget);
    await tester.tap(find.text('Want to read'));
    await tester.pumpAndSettle();
    expect(argsOf(bridge, 'want').last, {'series': 10, 'want': true});
    expect(find.text('Wanted'), findsOneWidget);
    await tester.pageBack();
    await tester.pumpAndSettle();

    await tester.tap(find.widgetWithText(ListTile, 'Want to read'));
    await tester.pumpAndSettle();
    await tester.tap(coverOf('Bone'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Wanted'));
    await tester.pumpAndSettle();
    await tester.pageBack();
    await tester.pumpAndSettle();
    expect(shelved(tester), ['Codex', 'Akira'], reason: 'the shelf follows');
  });

  testWidgets('a work whose want is not known offers no choice', (
    tester,
  ) async {
    final bridge = FakeLibrary()..fails['wanted'] = fault('storage');
    await shelf(tester, homeOn(bridge));
    await tester.tap(coverOf('Akira'));
    await tester.pumpAndSettle();
    expect(find.text('Go on: 1 · Two, p. 2'), findsOneWidget);
    expect(find.text('Want to read'), findsNothing);
    expect(find.text('Wanted'), findsNothing);
  });

  testWidgets('a want the library refuses says why, and changes nothing', (
    tester,
  ) async {
    final bridge = FakeLibrary()..fails['want'] = fault('no_person');
    await shelf(tester, homeOn(bridge));
    await tester.tap(coverOf('Akira'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Want to read'));
    await tester.pumpAndSettle();
    expect(
      find.textContaining('This device isn\'t paired for a person yet.'),
      findsOneWidget,
    );
    expect(find.text('Want to read'), findsOneWidget);
  });

  group('a search', () {
    Future<void> type(WidgetTester tester, String words) async {
      await tester.enterText(find.byType(TextField), words);
      await tester.pump();
    }

    testWidgets('asks the library once typing rests, and shows what it '
        'found', (tester) async {
      final bridge = FakeLibrary();
      await shelf(tester, homeOn(bridge));
      await type(tester, 'b');
      await tester.pump(Library.searchAfter ~/ 2);
      await type(tester, 'bo ');
      expect(bridge.of('search'), isEmpty);
      await tester.pump(Library.searchAfter);
      await tester.pumpAndSettle();
      expect(argsOf(bridge, 'search'), [
        {'query': 'bo'},
      ]);
      expect(shelved(tester), ['Bone']);
      expect(find.text('Found'), findsOneWidget);
      expect(find.text('More'), findsNothing);

      await type(tester, 'o');
      await tester.pump(Library.searchAfter);
      await tester.pumpAndSettle();
      expect(shelved(tester), ['Bone', 'Codex'], reason: 'not only loaded');

      await type(tester, '  ');
      await tester.pump(Library.searchAfter);
      await tester.pumpAndSettle();
      expect(bridge.of('search'), hasLength(2), reason: 'spaces ask nothing');
      expect(shelved(tester), ['Akira', 'Bone'], reason: 'the shelf again');
    });

    testWidgets('is not asked again when only the cursor moves', (
      tester,
    ) async {
      final bridge = FakeLibrary();
      await shelf(tester, homeOn(bridge));
      await type(tester, 'bo');
      await tester.pump(Library.searchAfter);
      await tester.pumpAndSettle();
      await tester.tap(find.byType(TextField));
      await tester.pump();
      tester.widget<TextField>(find.byType(TextField)).controller!.selection =
          const TextSelection(baseOffset: 0, extentOffset: 2);
      await tester.pump();
      await type(tester, 'bo ');
      expect(shelved(tester), ['Bone'], reason: 'still shown, not asked');
      await tester.pump(Library.searchAfter);
      await tester.pumpAndSettle();
      expect(bridge.of('search'), hasLength(1));
    });

    testWidgets('an older search answered late does not take the place of '
        'a newer', (tester) async {
      final bridge = FakeLibrary();
      final progress = HeldProgress(LibraryClient(bridge));
      await shelf(tester, homeOn(bridge, progress: progress));
      progress.held = 'series 20';
      await type(tester, 'o');
      await tester.pump(Library.searchAfter);
      await tester.pump();
      expect(argsOf(bridge, 'search'), [
        {'query': 'o'},
      ]);
      await type(tester, 'bon');
      await tester.pump(Library.searchAfter);
      await tester.pumpAndSettle();
      expect(shelved(tester), ['Bone']);
      progress.gate.complete();
      await tester.pumpAndSettle();
      expect(shelved(tester), ['Bone']);
    });

    testWidgets('a work found and opened is known as opened', (tester) async {
      final bridge = FakeLibrary();
      await shelf(tester, homeOn(bridge));
      await type(tester, 'aki');
      await tester.pump(Library.searchAfter);
      await tester.pumpAndSettle();
      expect(find.text('2 chapters'), findsNothing, reason: 'not opened yet');
      await tester.tap(coverOf('Akira'));
      await tester.pumpAndSettle();
      await tester.pageBack();
      await tester.pumpAndSettle();
      expect(shelved(tester), ['Akira']);
      expect(
        find.text('2 chapters'),
        findsOneWidget,
        reason: 'its chapters known',
      );
      await tester.tap(coverOf('Akira'));
      await tester.pumpAndSettle();
      expect(bridge.of('volumes'), hasLength(1));
    });

    testWidgets('asks with no more than the library takes', (tester) async {
      final bridge = FakeLibrary();
      await shelf(tester, homeOn(bridge));
      await type(tester, '書' * (maxQuery + 5));
      await tester.pump(Library.searchAfter);
      await tester.pumpAndSettle();
      final asked = (argsOf(bridge, 'search').single as Map)['query'] as String;
      expect(asked.runes, hasLength(maxQuery));
      expect(find.textContaining('Nothing here holds'), findsOneWidget);
    });

    testWidgets('the library refuses says why', (tester) async {
      final bridge = FakeLibrary()..fails['search'] = fault('storage');
      await shelf(tester, homeOn(bridge));
      await type(tester, 'bo');
      await tester.pump(Library.searchAfter);
      await tester.pumpAndSettle();
      expect(
        find.text('The library can\'t be reached right now.'),
        findsOneWidget,
      );
    });
  });

  testWidgets('more works that come once another shelf is shown are '
      'dropped', (tester) async {
    final bridge = FakeLibrary(perPage: 1);
    final library = homeOn(bridge);
    await shelf(tester, library);
    final late = bridge.holds['series'] = Completer<void>();
    await tester.tap(find.text('More'));
    await tester.pump();
    await tester.tap(find.widgetWithText(ListTile, 'Start here'));
    await tester.pumpAndSettle();
    late.complete();
    await tester.pumpAndSettle();
    expect(library.works, isEmpty, reason: 'a list holds chapters');
    expect(find.widgetWithText(ListTile, 'Akira · Two'), findsOneWidget);
    expect(find.text('More'), findsNothing);

    bridge.holds.remove('series');
    await tester.tap(find.widgetWithText(ListTile, 'All books'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('More'));
    await tester.pumpAndSettle();
    expect(shelved(tester), ['Akira', 'Bone'], reason: 'More works again');
  });

  testWidgets('a shelf left while its works were still coming does not '
      'take the place of the one chosen after', (tester) async {
    final bridge = FakeLibrary();
    final progress = HeldProgress(LibraryClient(bridge));
    await shelf(tester, homeOn(bridge, progress: progress));
    progress.held = 'series 20';
    await tester.tap(find.widgetWithText(ListTile, 'Classics'));
    await tester.pump();
    expect(bridge.of('series').last.args, containsPair('collection', 7));
    await tester.tap(find.widgetWithText(ListTile, 'Want to read'));
    await tester.pumpAndSettle();
    expect(shelved(tester), ['Bone']);
    progress.gate.complete();
    await tester.pumpAndSettle();
    expect(shelved(tester), ['Bone']);
  });

  for (final failing in [false, true]) {
    test('a want ${failing ? 'failing' : 'answered'} late by an earlier '
        'opening does not undo a want made since', () async {
      final bridge = FakeLibrary()..answerEarly.add('wanted');
      final library = homeOn(bridge);
      await library.load();
      final work = library.works.first;
      final held = bridge.holds['wanted'] = Completer<void>();
      final opening = library.open(work);
      await pumpEventQueue();
      expect(bridge.of('wanted'), hasLength(1));
      await library.want(work, true);
      expect(library.wants(work), isTrue);
      if (failing) bridge.fails['wanted'] = fault('storage');
      held.complete();
      await opening;
      expect(library.wants(work), isTrue);
    });
  }

  test('a page turned while a work is first opened is not undone by that '
      'opening', () async {
    final bridge = FakeLibrary();
    final library = homeOn(bridge);
    await library.load();
    final work = library.works.first;
    final held = bridge.holds['volumes'] = Completer<void>();
    final opening = library.open(work);
    await pumpEventQueue();
    await library.remember(work, 1, 5);
    held.complete();
    final opened = await opening;
    expect(library.here(opened)?.volume, 1);
    expect(library.here(opened)?.page, 5);
  });

  test('a place in a volume the work does not have is not offered', () async {
    final at = DateTime.utc(2026, 12, 14);
    final probe = Library(SampleLibrary(), MemoryProgress());
    await probe.load();
    final first = probe.works.first;
    final library = Library(
      SampleLibrary(),
      MemoryProgress(
        seed: {
          first.key: [
            Position(
              device: 'This browser',
              volume: first.volumes.length,
              page: 1,
              at: at,
            ),
            Position(device: 'Phone', volume: -1, page: 1, at: at),
          ],
        },
      ),
      now: () => at,
    );
    await library.load();
    final work = await library.open(library.works.first);
    expect(library.here(work), isNull);
    expect(library.elsewhere(work), isNull);
    expect(library.reading, isEmpty);
  });

  test('an opening stalled before it asks about the want does not undo what '
      'a later opening found', () async {
    final bridge = FakeLibrary();
    final progress = HeldProgress(LibraryClient(bridge));
    final library = homeOn(bridge, progress: progress);
    await library.load();
    final work = await library.open(library.works.first);
    progress
      ..held = work.key
      ..once = true;
    final first = library.open(work);
    await pumpEventQueue();
    bridge.wanted.add(work.series!);
    await library.open(work);
    expect(library.wants(work), isTrue);
    bridge.fails['wanted'] = fault('storage');
    progress.gate.complete();
    await first;
    expect(library.wants(work), isTrue);
  });

  test('a place answered late by an earlier opening does not undo a page '
      'turned since', () async {
    final bridge = FakeLibrary();
    final progress = HeldProgress(LibraryClient(bridge));
    final library = homeOn(bridge, progress: progress);
    await library.load();
    final work = await library.open(library.works.first);
    progress.held = work.key;
    final opening = library.open(work);
    await pumpEventQueue();
    await library.remember(work, 1, 5);
    progress.gate.complete();
    await opening;
    expect(library.here(work)?.volume, 1);
    expect(library.here(work)?.page, 5);
  });

  test('a work opened twice has its volumes asked for once', () async {
    final bridge = FakeLibrary();
    final library = homeOn(bridge);
    await library.load();
    final bare = library.works.first;
    await library.open(bare);
    final again = await library.open(bare);
    expect(again.volumes, hasLength(2));
    expect(bridge.of('volumes'), hasLength(1));
  });

  test('a shelf chosen while the library is still loading keeps its own '
      'works', () async {
    final bridge = FakeLibrary();
    final progress = HeldProgress(LibraryClient(bridge))..held = 'series 11';
    final library = homeOn(bridge, progress: progress);
    final loading = library.load();
    await pumpEventQueue();
    await library.showShelf(
      const LibraryShelf(ShelfKind.collection, 'Classics', id: 7),
    );
    progress.gate.complete();
    await loading;
    expect([for (final w in library.works) w.title], ['Akira', 'Codex']);
  });

  test('a library that fails to load once a shelf is chosen leaves the '
      'shelf to say how it went', () async {
    final bridge = FakeLibrary();
    final progress = HeldProgress(LibraryClient(bridge))..held = 'series 11';
    final library = homeOn(bridge, progress: progress);
    final source = library.source;
    final loading = library.load();
    await pumpEventQueue();
    await library.showShelf(
      const LibraryShelf(ShelfKind.collection, 'Classics', id: 7),
    );
    progress
      ..fails = fault('storage')
      ..gate.complete();
    await loading;
    expect(library.source, same(source), reason: 'no fallback to the sample');
    expect(library.error, isNull);
    expect(library.notice, isNull);
    expect([for (final w in library.works) w.title], ['Akira', 'Codex']);
  });

  test('a library loaded while a shelf chosen is still coming keeps saying '
      'it is loading', () async {
    final bridge = FakeLibrary();
    final progress = HeldProgress(LibraryClient(bridge))..held = 'series 11';
    final library = homeOn(bridge, progress: progress);
    final loading = library.load();
    await pumpEventQueue();
    final held = bridge.holds['series'] = Completer<void>();
    final showing = library.showShelf(
      const LibraryShelf(ShelfKind.collection, 'Classics', id: 7),
    );
    await pumpEventQueue();
    progress.gate.complete();
    await loading;
    expect(library.loading, isTrue);
    held.complete();
    await showing;
    expect(library.loading, isFalse);
    expect([for (final w in library.works) w.title], ['Akira', 'Codex']);
  });

  testWidgets('an empty shelf says so, whatever spaces are in the search', (
    tester,
  ) async {
    final bridge = FakeLibrary(
      collections: const [
        {'id': 8, 'title': 'Empty', 'count': 0},
      ],
      inCollection: const {8: []},
    );
    await shelf(tester, homeOn(bridge));
    await tester.enterText(find.byType(TextField), '  ');
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(ListTile, 'Empty'));
    await tester.pumpAndSettle();
    expect(find.text('Nothing on this shelf yet'), findsOneWidget);
  });

  testWidgets('a phone has the shelves as chips', (tester) async {
    final bridge = FakeLibrary();
    await show(
      tester,
      Scaffold(body: LibraryTab(library: homeOn(bridge))),
      size: phone,
    );
    await tester.tap(find.widgetWithText(ChoiceChip, 'Want to read'));
    await tester.pumpAndSettle();
    expect(shelved(tester), ['Bone']);
  });

  testWidgets('a reading list shows its chapters in its order, and opens '
      'one where the person is in it', (tester) async {
    final bridge = FakeLibrary();
    await shelf(tester, homeOn(bridge));
    await tester.tap(find.widgetWithText(ListTile, 'Start here'));
    await tester.pumpAndSettle();
    expect(argsOf(bridge, 'reading_list'), [
      {'list': 30},
    ]);
    final akira = find.widgetWithText(ListTile, 'Akira · Two');
    final bone = find.widgetWithText(ListTile, 'Bone');
    expect(tester.getCenter(akira).dy, lessThan(tester.getCenter(bone).dy));
    expect(
      find.descendant(of: bone, matching: find.text('EPUB: not read here yet')),
      findsOneWidget,
    );

    await tester.tap(akira);
    await tester.pumpAndSettle();
    expect(find.byType(Reader), findsOneWidget);
    expect(page(1, 2), findsOneWidget, reason: 'chapter Two, page 1 from 0');
  });

  testWidgets('a reading list the library refuses says so', (tester) async {
    final bridge = FakeLibrary()..fails['reading_list'] = fault('not_found');
    await shelf(tester, homeOn(bridge));
    await tester.tap(find.widgetWithText(ListTile, 'Start here'));
    await tester.pumpAndSettle();
    expect(find.text('Not found, or not yours to read.'), findsOneWidget);
  });

  testWidgets('a series opens where the library says the person goes on', (
    tester,
  ) async {
    final bridge = FakeLibrary();
    await shelf(tester, homeOn(bridge));
    await tester.tap(coverOf('Akira'));
    await tester.pumpAndSettle();
    expect(argsOf(bridge, 'volumes'), [
      {'series': 10},
    ]);
    expect(argsOf(bridge, 'continue'), [
      {'series': 10},
    ]);
    expect(argsOf(bridge, 'progress'), [
      {'chapter': 1001},
    ]);
    expect(find.text('1 · One'), findsOneWidget);
    final goOn = find.text('Go on: 1 · Two, p. 2');
    expect(goOn, findsOneWidget, reason: 'page 1 from 0 is p. 2');

    await tester.tap(goOn);
    await tester.pumpAndSettle();
    expect(page(1, 2), findsOneWidget);
  });

  testWidgets('a work opened puts it on the reading row without fetching '
      'a page', (tester) async {
    final bridge = FakeLibrary();
    await shelf(tester, homeOn(bridge));
    await tester.tap(coverOf('Akira'));
    await tester.pumpAndSettle();
    await tester.pageBack();
    await tester.pumpAndSettle();
    expect(find.text('Reading'), findsOneWidget);
    expect(bridge.of('page'), isEmpty, reason: 'only the reader fetches');
  });

  testWidgets('the reader fetches the page shown, and the next ones ahead', (
    tester,
  ) async {
    final bridge = FakeLibrary(
      volumes: {
        10: [
          {
            'id': 100,
            'name': '',
            'chapters': [chapter(1000, 9)],
          },
        ],
      },
      continueAt: {},
    );
    await read(tester, homeOn(bridge), 'Akira', page: 4);
    expect(argsOf(bridge, 'page'), [
      {'chapter': 1000, 'page': 3},
      {'chapter': 1000, 'page': 4},
      {'chapter': 1000, 'page': 5},
    ]);
    final shown = tester.widget<Image>(
      find.descendant(of: page(0, 4), matching: find.byType(Image)),
    );
    expect((shown.image as MemoryImage).bytes, onePixel);

    await key(tester, LogicalKeyboardKey.arrowRight);
    expect(page(0, 5), findsOneWidget);
    expect(argsOf(bridge, 'page').skip(3), [
      {'chapter': 1000, 'page': 6},
    ], reason: 'page 5 was fetched already, and 6 is asked ahead');
  });

  testWidgets('where the person is is written once the pages rest, not at '
      'every turn', (tester) async {
    final bridge = FakeLibrary(
      volumes: {
        10: [
          {
            'id': 100,
            'name': '',
            'chapters': [chapter(1000, 9)],
          },
        ],
      },
    );
    await read(tester, homeOn(bridge), 'Akira');
    await key(tester, LogicalKeyboardKey.arrowRight);
    await key(tester, LogicalKeyboardKey.arrowRight);
    expect(page(0, 3), findsOneWidget);
    expect(bridge.of('set_progress'), isEmpty);

    await tester.pump(rest);
    expect(argsOf(bridge, 'set_progress'), [
      {'chapter': 1000, 'page': 2},
    ]);
    await tester.pump(rest * 2);
    expect(bridge.of('set_progress'), hasLength(1), reason: 'once');
  });

  testWidgets('a chapter left behind is written at once, and the reader '
      'left writes where it rests', (tester) async {
    final bridge = FakeLibrary();
    await read(tester, homeOn(bridge), 'Akira', page: 3);
    await key(tester, LogicalKeyboardKey.pageDown);
    expect(page(1, 1), findsOneWidget);
    expect(argsOf(bridge, 'set_progress'), [
      {'chapter': 1000, 'page': 3},
    ], reason: 'read through: its 3 pages');

    await key(tester, LogicalKeyboardKey.arrowRight);
    await tester.pumpWidget(const SizedBox());
    await tester.pump();
    expect(argsOf(bridge, 'set_progress'), [
      {'chapter': 1000, 'page': 3},
      {'chapter': 1001, 'page': 1},
    ]);
    expect(bridge.progress[1001], 1);
  });

  testWidgets('the last page on the screen reads a chapter through, and a '
      'turn back does not take that back', (tester) async {
    final bridge = FakeLibrary();
    await read(tester, homeOn(bridge), 'Akira');
    await key(tester, LogicalKeyboardKey.arrowRight);
    await key(tester, LogicalKeyboardKey.arrowRight);
    await tester.pump(rest);
    expect(argsOf(bridge, 'set_progress'), [
      {'chapter': 1000, 'page': 3},
    ]);

    await key(tester, LogicalKeyboardKey.arrowLeft);
    expect(page(0, 2), findsOneWidget);
    await tester.pump(rest);
    expect(argsOf(bridge, 'set_progress'), [
      for (final _ in bridge.of('set_progress')) {'chapter': 1000, 'page': 3},
    ], reason: 'still read through');
    expect(bridge.progress[1000], 3);
  });

  testWidgets('two facing pages that show the last read the chapter '
      'through', (tester) async {
    final bridge = FakeLibrary();
    await read(tester, homeOn(bridge), 'Akira', page: 2, size: wide);
    expect(page(0, 3), findsOneWidget, reason: '2 and 3 face each other');
    await tester.pump(rest);
    expect(argsOf(bridge, 'set_progress'), [
      {'chapter': 1000, 'page': 3},
    ]);
  });

  testWidgets('a work opened again asks again where the person goes on', (
    tester,
  ) async {
    final bridge = FakeLibrary();
    await shelf(tester, homeOn(bridge));
    await tester.tap(coverOf('Akira'));
    await tester.pumpAndSettle();
    expect(find.text('Go on: 1 · Two, p. 2'), findsOneWidget);
    await tester.pageBack();
    await tester.pumpAndSettle();

    bridge.progress[1001] = 2; // read on, on another device
    await tester.tap(coverOf('Akira'));
    await tester.pumpAndSettle();
    expect(find.text('Go on: 1 · Two, p. 3'), findsOneWidget);
    expect(bridge.of('volumes'), hasLength(1), reason: 'kept');
  });

  testWidgets('a last page brought on the screen by showing two pages '
      'reads the chapter through', (tester) async {
    final bridge = FakeLibrary();
    await read(tester, homeOn(bridge), 'Akira', page: 2);
    expect(page(0, 3), findsNothing);
    await tester.tap(find.byTooltip('One page'));
    await tester.pumpAndSettle();
    expect(page(0, 3), findsOneWidget);
    await tester.pump(rest);
    expect(argsOf(bridge, 'set_progress'), [
      {'chapter': 1000, 'page': 3},
    ]);
  });

  testWidgets('a chapter the library says is read through opens at its '
      'start', (tester) async {
    final bridge = FakeLibrary(progress: {1001: 3});
    await shelf(tester, homeOn(bridge));
    await tester.tap(coverOf('Akira'));
    await tester.pumpAndSettle();
    expect(find.text('Go on: 1 · Two, p. 1'), findsOneWidget);
  });

  testWidgets('a chapter with no pages is turned past, and no place is '
      'written in it', (tester) async {
    final bridge = FakeLibrary(
      volumes: {
        10: [
          {
            'id': 100,
            'name': '',
            'chapters': [chapter(1000, 3), chapter(1001, 0), chapter(1002, 2)],
          },
        ],
      },
      continueAt: {},
    );
    final library = homeOn(bridge);
    final work = await read(tester, library, 'Akira', volume: 2);
    await key(tester, LogicalKeyboardKey.pageUp);
    expect(find.text('This has no pages to show.'), findsOneWidget);
    expect(library.here(work)?.page, 1);
    await key(tester, LogicalKeyboardKey.end);
    await key(tester, LogicalKeyboardKey.pageUp);
    expect(page(0, 3), findsOneWidget);
    await tester.pumpWidget(const SizedBox());
    await tester.pump();
    expect([
      for (final a in argsOf(bridge, 'set_progress')) (a as Map)['chapter'],
    ], isNot(contains(1001)));
  });

  testWidgets('an EPUB chapter says it cannot be read here, and its pages '
      'are not asked for', (tester) async {
    final bridge = FakeLibrary();
    final work = await read(tester, homeOn(bridge), 'Bone', volume: 1);
    expect(work.volumes[1].format, Format.epub);
    expect(
      find.text('This is an EPUB, which cannot be read here yet.'),
      findsOneWidget,
    );
    expect([
      for (final a in argsOf(bridge, 'page'))
        if ((a as Map)['chapter'] == 1101) a,
    ], isEmpty);
    await tester.pumpWidget(const SizedBox());
    await tester.pump();
    expect(
      bridge.of('set_progress'),
      isEmpty,
      reason: 'a chapter not read here is not said to be read',
    );
  });

  test('a later place in a chapter takes the turn of one that failed to be '
      'written', () async {
    final bridge = FakeLibrary();
    final library = homeOn(bridge);
    await library.load();
    final work = await library.open(
      library.works.firstWhere((w) => w.title == 'Akira'),
    );
    bridge.fails['set_progress'] = fault('storage', 'kavita said 500');
    await library.remember(work, 0, 2);
    await library.leave();
    expect(library.unwritten(work), isNotNull);

    bridge.fails.remove('set_progress');
    await library.remember(work, 0, 3);
    await library.leave();
    expect(argsOf(bridge, 'set_progress'), [
      {'chapter': 1000, 'page': 1},
      {'chapter': 1000, 'page': 2},
    ], reason: 'the older place is not written after the newer');
    expect(bridge.progress[1000], 2);
    expect(library.unwritten(work), isNull);
  });

  testWidgets('a place written late and failing is not kept once a later '
      'one is given', (tester) async {
    final bridge = FakeLibrary();
    final library = homeOn(bridge);
    await library.load();
    final work = await library.open(
      library.works.firstWhere((w) => w.title == 'Akira'),
    );
    final held = bridge.holds['set_progress'] = Completer<void>();
    bridge.fails['set_progress'] = fault('storage', 'kavita said 500');
    await library.remember(work, 0, 2);
    await tester.pump(rest);
    expect(argsOf(bridge, 'set_progress'), [
      {'chapter': 1000, 'page': 1},
    ], reason: 'the pages rested; its write is on its way');

    await library.remember(work, 0, 3);
    bridge.holds.remove('set_progress');
    held.complete();
    await tester.pump();
    bridge.fails.remove('set_progress');
    await library.leave();
    expect(argsOf(bridge, 'set_progress'), [
      {'chapter': 1000, 'page': 1},
      {'chapter': 1000, 'page': 2},
    ], reason: 'the earlier place is not tried again after the later');
    expect(bridge.progress[1000], 2);
    expect(library.unwritten(work), isNull);
  });

  testWidgets('a turn back to a place written before is written again', (
    tester,
  ) async {
    final bridge = FakeLibrary();
    final library = homeOn(bridge);
    await library.load();
    final work = await library.open(
      library.works.firstWhere((w) => w.title == 'Akira'),
    );
    await library.remember(work, 0, 2);
    await tester.pump(rest);
    bridge.fails['set_progress'] = fault('storage', 'kavita said 500');
    await library.remember(work, 0, 3);
    await tester.pump(rest);
    expect(library.unwritten(work), isNotNull);

    bridge.fails.remove('set_progress');
    await library.remember(work, 0, 2);
    await library.leave();
    expect(argsOf(bridge, 'set_progress'), [
      {'chapter': 1000, 'page': 1},
      {'chapter': 1000, 'page': 2},
      {'chapter': 1000, 'page': 1},
    ], reason: 'another device, or the failed write, may have moved it');
    expect(bridge.progress[1000], 1);
    expect(library.unwritten(work), isNull);
  });

  testWidgets('a write on its way that fails once the reader has turned back '
      'to the place already written leaves nothing unwritten', (tester) async {
    final bridge = FakeLibrary();
    final library = homeOn(bridge);
    await library.load();
    final work = await library.open(
      library.works.firstWhere((w) => w.title == 'Akira'),
    );
    await library.remember(work, 0, 2);
    await tester.pump(rest);
    final held = bridge.holds['set_progress'] = Completer<void>();
    bridge.fails['set_progress'] = fault('storage', 'kavita said 500');
    await library.remember(work, 0, 3);
    await tester.pump(rest);
    await library.remember(work, 0, 2);
    bridge.holds.remove('set_progress');
    held.complete();
    await tester.pump();
    bridge.fails.remove('set_progress');
    await library.leave();
    expect(argsOf(bridge, 'set_progress'), [
      {'chapter': 1000, 'page': 1},
      {'chapter': 1000, 'page': 2},
      {'chapter': 1000, 'page': 1},
    ], reason: 'the turn back is written, whatever the library had');
    expect(library.unwritten(work), isNull);
  });

  testWidgets('trying again twice writes the place once', (tester) async {
    final bridge = FakeLibrary();
    final library = homeOn(bridge);
    await library.load();
    final work = await library.open(
      library.works.firstWhere((w) => w.title == 'Akira'),
    );
    bridge.fails['set_progress'] = fault('storage', 'kavita said 500');
    await library.remember(work, 0, 2);
    await library.leave();
    expect(library.unwritten(work), isNotNull);

    bridge.fails.remove('set_progress');
    final held = bridge.holds['set_progress'] = Completer<void>();
    final first = library.leave();
    final second = library.leave();
    await tester.pump();
    bridge.holds.remove('set_progress');
    held.complete();
    await first;
    await second;
    expect(argsOf(bridge, 'set_progress'), [
      {'chapter': 1000, 'page': 1},
      {'chapter': 1000, 'page': 1},
    ], reason: 'the failed write, and one try again');
    expect(library.unwritten(work), isNull);
  });

  testWidgets('the reader left waits for a write on its way, and says if it '
      'failed', (tester) async {
    final bridge = FakeLibrary();
    final library = homeOn(bridge);
    await library.load();
    final work = await library.open(
      library.works.firstWhere((w) => w.title == 'Akira'),
    );
    final held = bridge.holds['set_progress'] = Completer<void>();
    bridge.fails['set_progress'] = fault('storage', 'kavita said 500');
    await library.remember(work, 0, 2);
    await tester.pump(rest);
    expect(bridge.of('set_progress'), hasLength(1));

    Object? said = 'not left yet';
    unawaited(library.leave().then((_) => said = library.unwritten(work)));
    await tester.pump();
    expect(said, 'not left yet');
    held.complete();
    await tester.pump();
    expect(said, isNotNull);
    expect(said, isNot('not left yet'));
  });

  group('a refusal is told in words', () {
    testWidgets('a device paired for no one sees the sample, and why', (
      tester,
    ) async {
      final bridge = FakeLibrary()..fails['series'] = fault('no_person');
      await shelf(tester, homeOn(bridge));
      expect(
        find.textContaining('This device isn\'t paired for a person yet.'),
        findsOneWidget,
      );
      expect(find.textContaining('a sample'), findsOneWidget);
      expect(shelved(tester), contains('三國志'));
    });

    testWidgets('a page whose pairing lacks the library sees the sample', (
      tester,
    ) async {
      final bridge = FakeLibrary()
        ..fails['series'] = const LinkError(
          fault: FaultCode.denied,
          message: 'not paired for pub-library',
        );
      await shelf(tester, homeOn(bridge));
      expect(
        find.text('This page\'s pairing does not include the library.'),
        findsOneWidget,
      );
      expect(shelved(tester), contains('三國志'));
    });

    testWidgets('a series not the person\'s is not found', (tester) async {
      final bridge = FakeLibrary()..fails['volumes'] = fault('not_found');
      await shelf(tester, homeOn(bridge));
      await tester.tap(coverOf('Bone'));
      await tester.pumpAndSettle();
      expect(find.text('Not found, or not yours to read.'), findsOneWidget);
    });

    testWidgets('a page the library fails is out of reach', (tester) async {
      final bridge = FakeLibrary();
      final library = homeOn(bridge);
      bridge.fails['page'] = fault('storage', 'kavita said 500');
      await read(tester, library, 'Akira');
      expect(
        find.descendant(
          of: page(0, 1),
          matching: find.text('The library can\'t be reached right now.'),
        ),
        findsOneWidget,
      );
    });

    testWidgets('a place the library fails to write is kept, said on the '
        'work\'s page, and written once it can be', (tester) async {
      final bridge = FakeLibrary();
      final library = homeOn(bridge);
      await library.load();
      final work = await library.open(
        library.works.firstWhere((w) => w.title == 'Akira'),
      );
      bridge.fails['set_progress'] = fault('storage', 'kavita said 500');
      await library.remember(work, 0, 3);
      await library.leave();
      expect(bridge.progress.containsKey(1000), isFalse);

      const said =
          'Where you stopped is not kept yet: '
          'The library can\'t be reached right now.';
      final other = library.works.firstWhere((w) => w.title == 'Bone');
      await show(tester, WorkPage(library: library, work: other));
      expect(find.text(said), findsNothing, reason: 'not read in this one');

      await show(
        tester,
        WorkPage(key: const ValueKey('Akira'), library: library, work: work),
      );
      expect(find.text(said), findsOneWidget);

      bridge.fails.remove('set_progress');
      await tester.tap(find.widgetWithText(TextButton, 'Try again'));
      await tester.pumpAndSettle();
      expect(bridge.progress[1000], 2);
      expect(find.text(said), findsNothing);
    });

    testWidgets('more works that fail to come say so, and may be asked '
        'again', (tester) async {
      final bridge = FakeLibrary();
      final library = homeOn(bridge);
      await shelf(tester, library);
      bridge.fails['series'] = fault('storage');
      await tester.tap(find.text('More'));
      await tester.pumpAndSettle();
      expect(
        find.text('The library can\'t be reached right now.'),
        findsOneWidget,
      );
      expect(find.text('More'), findsOneWidget);
      expect(library.notice, isNull, reason: 'the shelf stays the home\'s');
    });
  });

  group('a page slow to come', () {
    final wait = find.byKey(const ValueKey('page wait'));
    String said(WidgetTester tester) => tester.widget<Text>(wait).data!;

    Future<void> waitFor(WidgetTester tester, Future<Uint8List> image) =>
        tester.pumpWidget(
          MaterialApp(
            theme: WabTheme.materialTheme(lightTheme: true),
            home: Scaffold(
              body: Center(child: FetchedPage(image: image)),
            ),
          ),
        );

    const moment = Duration(milliseconds: 100);

    testWidgets('says nothing before a while has passed', (tester) async {
      await waitFor(tester, Completer<Uint8List>().future);
      expect(find.byType(CircularProgressIndicator), findsOneWidget);
      await tester.pump(FetchedPage.slow - moment);
      expect(wait, findsNothing);
    });

    testWidgets('says why once a while has passed, and that it is still '
        'coming once a minute has', (tester) async {
      await waitFor(tester, Completer<Uint8List>().future);
      await tester.pump(FetchedPage.slow);
      expect(said(tester), FetchedPage.slowNote);
      expect(find.byType(CircularProgressIndicator), findsOneWidget);

      await tester.pump(FetchedPage.long - FetchedPage.slow - moment);
      expect(said(tester), FetchedPage.slowNote);
      await tester.pump(moment);
      expect(said(tester), '${FetchedPage.slowNote} ${FetchedPage.longNote}');
    });

    testWidgets('the page come takes the place of what was said', (
      tester,
    ) async {
      final image = Completer<Uint8List>();
      await waitFor(tester, image.future);
      await tester.pump(FetchedPage.long);
      expect(wait, findsOneWidget);
      image.complete(onePixel);
      await tester.pump();
      expect(wait, findsNothing);
      expect(find.byType(CircularProgressIndicator), findsNothing);
      expect(find.byType(Image), findsOneWidget);
    });

    testWidgets('a page that comes before a while has passed is not '
        'disturbed after', (tester) async {
      final image = Completer<Uint8List>();
      await waitFor(tester, image.future);
      await tester.pump(FetchedPage.slow - moment);
      image.complete(onePixel);
      await tester.pump();
      final shown = tester.widget<Image>(find.byType(Image));
      await tester.pump(FetchedPage.long);
      expect(
        tester.widget<Image>(find.byType(Image)),
        same(shown),
        reason: 'no wait is timed once the page has come',
      );
    });

    testWidgets('another page waited for is a wait from its start', (
      tester,
    ) async {
      await waitFor(tester, Completer<Uint8List>().future);
      await tester.pump(FetchedPage.long);
      expect(wait, findsOneWidget);
      await waitFor(tester, Completer<Uint8List>().future);
      expect(wait, findsNothing);
      await tester.pump(FetchedPage.slow);
      expect(said(tester), FetchedPage.slowNote);
    });

    testWidgets('an image fetched again keeps the page shown, and says '
        'nothing of a wait', (tester) async {
      await waitFor(tester, Future.value(onePixel));
      await tester.pump();
      expect(find.byType(Image), findsOneWidget);
      await waitFor(tester, Completer<Uint8List>().future);
      await tester.pump(FetchedPage.long);
      expect(find.byType(Image), findsOneWidget);
      expect(wait, findsNothing);
    });

    testWidgets('a page asked again after it failed is waited for again', (
      tester,
    ) async {
      final failed = Completer<Uint8List>();
      await waitFor(tester, failed.future);
      failed.completeError(fault('storage'));
      await tester.pump();
      const trouble = 'The library can\'t be reached right now.';
      expect(find.text(trouble), findsOneWidget);
      await waitFor(tester, Completer<Uint8List>().future);
      expect(find.text(trouble), findsNothing);
      expect(find.byType(CircularProgressIndicator), findsOneWidget);
      await tester.pump(FetchedPage.slow);
      expect(said(tester), FetchedPage.slowNote);
    });

    testWidgets('the reader left leaves no wait timed', (tester) async {
      final bridge = FakeLibrary()..holdPages = Completer<void>();
      final library = homeOn(bridge);
      await library.load();
      final work = await library.open(
        library.works.firstWhere((w) => w.title == 'Akira'),
      );
      tester.view.physicalSize = phone;
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.reset);
      await tester.pumpWidget(
        MaterialApp(
          theme: WabTheme.materialTheme(lightTheme: true),
          home: Reader(library: library, work: work),
        ),
      );
      await tester.pump(FetchedPage.slow);
      expect(
        find.descendant(of: page(0, 1), matching: wait),
        findsOneWidget,
        reason: 'the page in the reader says why it is slow',
      );

      await tester.pumpWidget(const SizedBox());
      await tester.pump(FetchedPage.long);
      // A timer still running here fails the test as it ends.
    });
  });
}
